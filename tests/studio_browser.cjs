// Chromium drives the production Studio UI. Only navigator.hid is bridged to
// the simulator's interrupt OUT/IN endpoints; all replies come from the UF2.
const { app, BrowserWindow, session } = require("electron");
const origin = process.argv.at(-2);
const profile = process.argv.at(-1);
const inject = (platform) => {
  Object.defineProperty(navigator, "userAgentData", {value: {platform}});
  window.board = async (...args) => {
    const result = await fetch("/__sim", {method:"POST", body:JSON.stringify(args)});
    if (!result.ok) throw Error(await result.text());
    return result.json();
  };
  class Device extends EventTarget {
    async open() { this.opened = true; }
    async close() { this.opened = false; }
    async sendReport(id, bytes) {
      if (id !== 0) throw Error("unexpected report ID");
      const reply = await board("hid", [...bytes]);
      const event = new Event("inputreport");
      event.reportId = 0;
      event.data = new DataView(Uint8Array.from(reply).buffer);
      this.dispatchEvent(event);
    }
  }
  const hid = new EventTarget();
  hid.requestDevice = async () => [new Device()];
  Object.defineProperty(navigator, "hid", {value:hid});
};
async function exercise(afterCut, profile) {
  const el = id => document.getElementById(id);
  const assert = (ok,msg) => { if (!ok) throw Error(msg + " / " + el("status").textContent); };
  async function wait(test, msg) {
    for (let i=0;i<1500;i++) {
      if (test()) return;
      await new Promise(resolve => setTimeout(resolve,20));
    }
    assert(false,msg);
  }
  const change = (id,value) => {
    const node=el(id);
    if(node.type==="checkbox") node.checked=value; else node.value=String(value);
    node.dispatchEvent(new Event("change",{bubbles:true}));
  };
  async function connect() {
    console.log("connect/disconnect");
    el("connect").click();
    if(el("confirm-dialog").open) el("confirm-dialog").close("continue");
    await wait(()=>el("connection-label").textContent==="接続済み","connection");
  }
  async function unlock() {
    el("unlock").click();
    await wait(()=>el("unlock-status").textContent.includes("両端"),"unlock polling");
    await board("unlock");
    await wait(()=>!el("unlock-dialog").open,"physical unlock");
  }
  async function reconnect() {
    console.log("connect/disconnect");
    el("connect").click();
    if(el("confirm-dialog").open) el("confirm-dialog").close("continue");
    await wait(()=>el("connection-label").textContent==="未接続","disconnect");
    await connect();
  }
  async function save() {
    console.log("saving");
    el("save").click();
    await wait(()=>el("progress").hidden,"save finished");
    assert(el("status").textContent.includes("読み戻して"),"save/readback");
  }
  function pick(id,query) {
    el(id).click();
    el("key-search").value=query;
    el("key-search").dispatchEvent(new Event("input"));
    const button=el("key-options").querySelector("button");
    assert(button, id + " " + query);
    button.click();
  }
  function check(first, repeat) {
    assert(el("host-mode").value === (first ? "standard" : "mac"), "shortcut host readback");
    assert(el("first-up").checked === first && el("repeat-enabled").checked === repeat,"switch readback");
    assert(el("repeat-delay").value==="80" && el("repeat-interval").value==="40","repeat timing");
    assert(el("timing-hold").value==="220" && el("rule-list").textContent.includes("KA-"),"dictionary & hold timing");
  }
  await wait(()=>typeof el("connect").onclick==="function","Studio initialization");
  await connect();
  if (!afterCut) {
  assert(el("edit-profile").value === profile,"detected firmware profile");
  assert(el("host-mode").value === "default" && !el("host-mode").disabled,"host mode availability");
  await board("factory", (await (await fetch("./data.json")).json()).defaults[profile].flat(), profile);
  assert(!el("repeat-enabled").checked && el("repeat-delay").value==="200" && el("repeat-interval").value==="30","IME defaults");
  await unlock();
  document.querySelector('[data-logical="1"]').click();
  el("tap-code").click();
  el("key-search").value = "KC_MSTP";
  el("key-search").dispatchEvent(new Event("input"));
  assert(!el("key-options").querySelector("button"), "unsupported media stop offered");
  el("key-picker-close").click();
  pick("tap-code","KC_F6");
  pick("hold-code","KC_LCTL");
  await wait(()=>!el("apply-key").disabled,"key picker close");
  el("apply-key").click();
  assert(el("hold-code").value.includes("Ctrl"), "connected firmware default on Mac browser");
  assert(!el("host-detected").hidden, "detected platform option");
  change("host-mode","detected");
  assert(el("host-mode").value === (profile === "jp" ? "mac" : "standard"), "detected mode");
  if (profile === "en") change("host-mode","mac");
  // The editor describes the assigned key. The board shows its mapped output.
  const editedKey = document.querySelector('[data-logical="1"]');
  assert(el("hold-code").value.includes("⌃"), "assigned Mac Control key");
  assert(editedKey.dataset.tip.includes("Control"), "board tooltip");
  assert(editedKey.querySelector("small").textContent === "⌘", "mapped Command legend");
  change("mejiro-enabled",true);
  change("timing-hold",220);
  change("first-up",false);
  change("repeat-enabled",true);
  change("repeat-delay",80);
  change("repeat-interval",40);
  change("rule-kind",0);
  el("rule-key").value="KA-";
  el("rule-value").value="z";
  el("rule-submit").click();
  await save();
  await board("outputs",false,true);
  await board("cycle");
  await reconnect();
  check(false,true);
  await board("outputs",false,true);
  await unlock();
  change("host-mode",profile === "en" ? "detected" : "standard");
  change("first-up",true);
  change("repeat-enabled",false);
  await board("cut-next");
  el("save").click();
  await wait(()=>el("progress").hidden,"cut during upload");
  assert(!el("status").textContent.includes("読み戻して"),"torn save was acknowledged");
  return; // Reopen the studio in a fresh browser session after the power cut.
  }
  check(false,true);
  await unlock();
  change("host-mode",profile === "en" ? "detected" : "standard");
  change("first-up",true);
  change("repeat-enabled",false);
  await save();
  await board("cycle");
  await reconnect();
  check(true,false);
  await board("outputs",true,false);
  await board("torn");
  await reconnect();
  check(false,true);
  await board("outputs",false,true);
  await board("capacity");
}
app.whenReady().then(async () => {
  session.defaultSession.webRequest.onBeforeRequest((info,cb) =>
    cb({cancel:info.url.startsWith("http") && !info.url.startsWith(origin + "/")}));
  const preload = require("node:path").join(app.getPath("userData"), "studio-preload.cjs");
  require("node:fs").writeFileSync(preload, "require('electron').contextBridge.executeInMainWorld({func:" + inject.toString() + ", args:" + JSON.stringify([profile === "jp" ? "macOS" : "Linux"]) + "});");
  const win=new BrowserWindow({show:false,webPreferences:{offscreen:true,preload,backgroundThrottling:false}});
  win.webContents.on("console-message", details => console.log("browser", details.message));
  win.webContents.on("render-process-gone", (_event,details) => {console.error(details); app.exit(1);});
  // Assertions below read Japanese controls for both firmware profiles.
  const site = origin + "/?lang=ja";
  console.log("Loading local site",site);
  await win.loadURL(site);
  async function expectTheme(theme) {
    for (let attempt = 0; attempt < 100; attempt++) {
      if (await win.webContents.executeJavaScript("document.documentElement.dataset.theme") === theme) return;
      await new Promise(resolve => setTimeout(resolve, 30));
    }
    throw Error("Theme mismatch for " + theme + ": " + await win.webContents.executeJavaScript(
      "JSON.stringify([document.documentElement.dataset.theme, matchMedia('(prefers-color-scheme: dark)').matches, document.getElementById('theme-choice').value])"));
  }
  const selectTheme = value => win.webContents.executeJavaScript(
    `{ const el = document.getElementById("theme-choice"); el.value = ${JSON.stringify(value)}; el.dispatchEvent(new Event("change")); }`);
  win.webContents.debugger.attach();
  const emulateTheme = value => win.webContents.debugger.sendCommand("Emulation.setEmulatedMedia", {
    features: [{ name: "prefers-color-scheme", value }]
  });
  await emulateTheme("dark");
  await expectTheme("dark");
  await emulateTheme("light");
  await expectTheme("light");
  await selectTheme("dark");
  await expectTheme("dark");
  await win.loadURL(site);
  await expectTheme("dark");
  await selectTheme("system");
  await expectTheme("light");
  console.log("PASS: system theme changes, manual override and return to automatic theme");
  console.log("Testing local site");
  await win.webContents.executeJavaScript("("+exercise.toString()+")(false,"+JSON.stringify(profile)+")");
  win.webContents.on("will-prevent-unload", event => event.preventDefault());
  await win.loadURL(site);
  await win.webContents.executeJavaScript("("+exercise.toString()+")(true,"+JSON.stringify(profile)+")");
  console.log("PASS: Chromium Studio save, GPIO unlock, cold boot, edited Tap/Hold and dictionary, both chord/repeat modes, interrupted upload and torn flash commit");
  app.exit(0);
}).catch(error=>{console.error(error);app.exit(1);});
