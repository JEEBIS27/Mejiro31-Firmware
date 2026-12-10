// SPDX-License-Identifier: GPL-3.0-or-later
#![no_std]
#![no_main]

mod debounce;
mod input;
mod profile;
mod report;
mod settings;
mod steno;
mod studio;

use core::cell::Cell;
use core::convert::Infallible;
use core::pin::pin;
use cortex_m::asm::{sev, wfe};
use embassy_executor::Spawner;
use embassy_futures::{
    block_on,
    join::join4,
    select::{Either, Either4, select, select4},
};
use embassy_rp::{
    Peri, bind_interrupts,
    gpio::{Flex, Input as GpioInput, Pin, Pull},
    multicore::{Stack, spawn_core1},
    peripherals::USB,
    usb::{Driver, InterruptHandler},
};
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, signal::Signal,
};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embassy_usb::{
    Builder, Handler,
    class::hid::{
        Config as HidConfig, HidBootProtocol, HidReaderWriter, HidSubclass, HidWriter, ReportId,
        RequestHandler, State,
    },
};
use embedded_hal::digital::{ErrorType, InputPin, OutputPin};
use input::{Input, Output};
use panic_halt as _;
use report::{HidState, PLOVER_REPORT_ID, Packet};
use rmk::{
    debounce::{DebounceState, DebouncerTrait},
    event::{KeyboardEvent, KeyboardEventPos},
    input_device::InputDevice,
    matrix::{KeyState, Matrix},
};
use static_cell::StaticCell;

bind_interrupts!(struct Irqs { USBCTRL_IRQ => InterruptHandler<USB>; });

// QMK selects a row by driving it low; unselected rows are inputs with pull-ups.
// Inverting RMK's active-high pin interface preserves both the COL2ROW diode
// direction and QMK's row-major ordering for keys changing together.
struct Row(Flex<'static>);
impl Row {
    fn new(pin: Peri<'static, impl Pin>) -> Self {
        let mut gpio = Flex::new(pin);
        gpio.set_pull(Pull::Up);
        gpio.set_low();
        gpio.set_as_input();
        Self(gpio)
    }
}
impl ErrorType for Row {
    type Error = Infallible;
}
impl OutputPin for Row {
    fn set_high(&mut self) -> Result<(), Infallible> {
        self.0.set_as_output();
        Ok(())
    }
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.0.set_as_input();
        Ok(())
    }
}

struct Column(GpioInput<'static>);
impl Column {
    fn new(pin: Peri<'static, impl Pin>) -> Self {
        Self(GpioInput::new(pin, Pull::Up))
    }
}
impl ErrorType for Column {
    type Error = Infallible;
}
impl InputPin for Column {
    fn is_high(&mut self) -> Result<bool, Infallible> {
        Ok(self.0.is_low())
    }
    fn is_low(&mut self) -> Result<bool, Infallible> {
        Ok(self.0.is_high())
    }
}

// Let RMK report each raw edge; global debounce needs the whole matrix.
struct RawEdges;
impl DebouncerTrait<4, 12> for RawEdges {
    fn detect_change_with_debounce(
        &mut self,
        _: usize,
        _: usize,
        pressed: bool,
        key: &KeyState,
    ) -> DebounceState {
        if pressed != key.pressed {
            DebounceState::Debounced
        } else {
            DebounceState::Ignored
        }
    }
}

struct Sample {
    event: Option<KeyboardEvent>,
    ms: u32,
}
static SAMPLES: Channel<CriticalSectionRawMutex, Sample, 128> = Channel::new();
static OUTPUT: Channel<CriticalSectionRawMutex, (u32, Output), 128> = Channel::new();
static PLOVER_IDLE_MS: Signal<CriticalSectionRawMutex, u32> = Signal::new();
static CONFIGURED: Signal<CriticalSectionRawMutex, bool> = Signal::new();

async fn scan(mut matrix: impl InputDevice<Event = KeyboardEvent>) {
    let mut deadline = Instant::now() + Duration::from_millis(1);
    loop {
        // Keep the pending scan alive across ticks: it may be waiting for a
        // selected row to settle and must always unselect it before moving on.
        let mut pending = pin!(matrix.read_event());
        loop {
            let event = match select(pending.as_mut(), Timer::at(deadline)).await {
                Either::First(key) => Some(key),
                Either::Second(_) => None,
            };
            let now = Instant::now();
            SAMPLES
                .send(Sample {
                    event,
                    ms: now.as_millis() as u32,
                })
                .await;
            sev();
            if now >= deadline {
                deadline = now + Duration::from_millis(1);
            }
            if event.is_some() {
                break;
            }
        }
    }
}

fn run_input() -> ! {
    // Core 1 exclusively owns the C input engine. Its synchronous callbacks
    // can wait for the USB task on core 0 without discarding a press/release.
    let mut engine = unsafe { Input::new() };
    let epoch = Cell::new(0);
    let mut unlock = studio::Unlock::default();
    let mut debounce = debounce::Debounce::default();
    let mut output = |event| {
        if event == Output::Bootloader {
            embassy_rp::rom_data::reset_to_usb_boot(0, 0);
        }
        block_on(OUTPUT.send((epoch.get(), event)));
    };
    loop {
        if let Some((image, len, revision)) = studio::PUBLISH.try_take() {
            epoch.set(revision);
            engine.configure(&image[..len], &mut output);
            studio::APPLIED.signal(image);
        }
        if unlock.starting() {
            engine.pause(&mut output);
        }
        match SAMPLES.try_receive() {
            Ok(Sample {
                event: Some(key),
                ms,
            }) => {
                if let KeyboardEventPos::Key(pos) = key.pos {
                    debounce.edge(pos.row, pos.col, key.pressed, ms);
                    engine.tick(ms, &mut output);
                }
            }
            Ok(Sample { event: None, ms }) => {
                debounce.flush(ms, |row, col, pressed| {
                    if !unlock.edge(row, col, pressed) {
                        engine.event(row, col, pressed, ms, &mut output)
                    }
                });
                unlock.tick(ms);
                engine.tick(ms, &mut output);
            }
            Err(_) => wfe(),
        }
    }
}

struct Connection;
impl Handler for Connection {
    fn configured(&mut self, configured: bool) {
        if !configured {
            studio::disconnect();
        }
        CONFIGURED.signal(configured);
    }
    fn reset(&mut self) {
        studio::disconnect();
        CONFIGURED.signal(false);
    }
    fn enabled(&mut self, enabled: bool) {
        if !enabled {
            studio::disconnect();
            CONFIGURED.signal(false);
        }
    }
}

struct PloverControl<'a> {
    keys: &'a Cell<[u8; 8]>,
    idle_ms: u32,
}

impl RequestHandler for PloverControl<'_> {
    fn get_report(&mut self, id: ReportId, buf: &mut [u8]) -> Option<usize> {
        if !matches!(id, ReportId::In(0 | PLOVER_REPORT_ID)) {
            return None;
        }
        let report = buf.get_mut(..9)?;
        report[0] = PLOVER_REPORT_ID;
        report[1..].copy_from_slice(&self.keys.get());
        Some(report.len())
    }

    fn get_idle_ms(&mut self, id: Option<ReportId>) -> Option<u32> {
        matches!(id, None | Some(ReportId::In(PLOVER_REPORT_ID))).then_some(self.idle_ms)
    }

    fn set_idle_ms(&mut self, id: Option<ReportId>, duration_ms: u32) {
        if matches!(id, None | Some(ReportId::In(PLOVER_REPORT_ID))) {
            self.idle_ms = duration_ms;
            PLOVER_IDLE_MS.signal(duration_ms);
        }
    }
}

async fn write_reports<'a>(
    mut writer: HidWriter<'a, Driver<'a, USB>, 34>,
    mut plover_writer: HidWriter<'a, Driver<'a, USB>, 9>,
    plover_keys: &Cell<[u8; 8]>,
    settings: &core::cell::RefCell<settings::Store>,
    epoch: &Cell<u32>,
) {
    let mut state = HidState::new();
    let mut connected = false;
    let mut idle_ms = u32::MAX;
    let mut last_plover = Instant::now();
    let mut retry_plover = false;
    let mut bytes = [0; 34];
    loop {
        let mut reports = [None; 4];
        let idle_timer = async {
            if connected && (retry_plover || idle_ms != u32::MAX) {
                let delay = if retry_plover { 100 } else { idle_ms };
                Timer::at(last_plover + Duration::from_millis(delay.into())).await;
            } else {
                core::future::pending::<()>().await;
            }
        };
        match select4(
            CONFIGURED.wait(),
            OUTPUT.receive(),
            PLOVER_IDLE_MS.wait(),
            idle_timer,
        )
        .await
        {
            Either4::First(online) => {
                connected = online;
                if online {
                    reports = state.snapshot().map(Some);
                }
            }
            Either4::Second((revision, Output::SaveFlags(flags))) => {
                if epoch.get() == revision {
                    settings.borrow_mut().save_flags(flags);
                }
            }
            Either4::Second((_, Output::StenoGap(ms))) => {
                if connected {
                    Timer::after_millis(u64::from(ms)).await;
                }
            }
            Either4::Second((_, event)) => {
                if let Output::Plover(keys) = event {
                    plover_keys.set(keys);
                }
                let mut slots = reports.iter_mut();
                state.apply(event, &mut |report| *slots.next().unwrap() = Some(report));
            }
            Either4::Third(rate) => {
                idle_ms = rate;
                last_plover = Instant::now();
            }
            Either4::Fourth(()) => reports[0] = Some(Packet::Plover(plover_keys.get())),
        }
        if connected {
            for report in reports.into_iter().flatten() {
                let packet = report.encode(&mut bytes);
                let result = if matches!(report, Packet::Plover(_)) {
                    // Match QMK's send timeout. An unopened vendor HID endpoint
                    // must not permanently block the keyboard on a shared host.
                    last_plover = Instant::now();
                    retry_plover = false;
                    match with_timeout(Duration::from_millis(100), plover_writer.write(packet))
                        .await
                    {
                        Ok(result) => result,
                        Err(_) => {
                            // Retry the latest state when the host starts polling
                            // again, even when the final transition was all-up.
                            retry_plover = true;
                            last_plover = Instant::now();
                            continue;
                        }
                    }
                } else {
                    writer.write(packet).await
                };
                if result.is_err() {
                    connected = false;
                    break;
                }
            }
        }
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    let mut rows = [
        Row::new(p.PIN_9),
        Row::new(p.PIN_10),
        Row::new(p.PIN_11),
        Row::new(p.PIN_12),
    ];
    let mut cols = [
        Column::new(p.PIN_25),
        Column::new(p.PIN_24),
        Column::new(p.PIN_23),
        Column::new(p.PIN_22),
        Column::new(p.PIN_21),
        Column::new(p.PIN_20),
        Column::new(p.PIN_8),
        Column::new(p.PIN_7),
        Column::new(p.PIN_6),
        Column::new(p.PIN_5),
        Column::new(p.PIN_4),
        Column::new(p.PIN_0),
    ];
    // Bootmagic samples the existing top-left switch before the USB stack starts.
    rows[0].set_high().unwrap();
    Timer::after_millis(5).await;
    let bootloader = cols[0].is_high().unwrap();
    rows[0].set_low().unwrap();
    if bootloader {
        embassy_rp::rom_data::reset_to_usb_boot(0, 0);
    }
    let matrix = Matrix::<_, _, _, 4, 12, false>::new(rows, cols, RawEdges);

    static ACTIVE: StaticCell<profile::Image> = StaticCell::new();
    static STAGE: StaticCell<profile::Image> = StaticCell::new();
    static RULES: StaticCell<mejiro_engine::RuleStore> = StaticCell::new();
    let rules = RULES.init_with(mejiro_engine::RuleStore::new);
    let store = settings::Store::new(p.FLASH, ACTIVE.init_with(|| [0; profile::MAX]), rules);
    let epoch = Cell::new(store.revision);
    let stage = STAGE.init_with(|| [0; profile::MAX]);
    let len = store.image().len();
    stage[..len].copy_from_slice(store.image());
    studio::PUBLISH.signal((stage, len, epoch.get()));
    let settings = core::cell::RefCell::new(store);
    // Registered-verb translation and preview can exceed 32 KiB on Cortex-M0+.
    static CORE1_STACK: StaticCell<Stack<65536>> = StaticCell::new();
    spawn_core1(p.CORE1, CORE1_STACK.init_with(Stack::new), run_input);
    let stage = studio::APPLIED.wait().await;

    let mut config = embassy_usb::Config::new(0x2784, 0x0001);
    config.manufacturer = Some("JEEBIS");
    config.product = Some("Mejiro31 RMK");
    config.max_packet_size_0 = 64;
    let (mut cfg, mut bos, mut control) = ([0; 192], [0; 64], [0; 128]);
    let mut connection = Connection;
    let mut hid = State::new();
    let mut plover_hid = State::new();
    let mut studio_hid = State::new();
    let plover_keys = Cell::new([0; 8]);
    let mut plover_control = PloverControl {
        keys: &plover_keys,
        idle_ms: u32::MAX,
    };
    let mut builder = Builder::new(
        Driver::new(p.USB, Irqs),
        config,
        &mut cfg,
        &mut bos,
        &mut [],
        &mut control,
    );
    builder.handler(&mut connection);
    let writer = HidWriter::new(
        &mut builder,
        &mut hid,
        HidConfig {
            report_descriptor: report::DESCRIPTOR,
            request_handler: None,
            poll_ms: 1,
            max_packet_size: 64,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );
    let plover_writer = HidWriter::new(
        &mut builder,
        &mut plover_hid,
        HidConfig {
            report_descriptor: report::PLOVER_DESCRIPTOR,
            request_handler: Some(&mut plover_control),
            poll_ms: 1,
            max_packet_size: 9,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );
    let studio_io = HidReaderWriter::new(
        &mut builder,
        &mut studio_hid,
        HidConfig {
            report_descriptor: studio::DESCRIPTOR,
            request_handler: None,
            poll_ms: 1,
            max_packet_size: 32,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );
    let mut usb = builder.build();
    join4(
        usb.run(),
        scan(matrix),
        write_reports(writer, plover_writer, &plover_keys, &settings, &epoch),
        studio::serve(studio_io, &settings, stage, rules, &epoch),
    )
    .await;
}
