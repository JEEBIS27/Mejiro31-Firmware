MEMORY {
    BOOT2 : ORIGIN = 0x10000000, LENGTH = 0x100
    FLASH : ORIGIN = 0x10000100, LENGTH = 0x1d6000 - 0x100 /* first EN settings sector */
    RAM   : ORIGIN = 0x20000000, LENGTH = 256K
}

EXTERN(BOOT2_FIRMWARE)

SECTIONS {
    /* ### Boot loader */
    .boot2 ORIGIN(BOOT2) :
    {
        KEEP(*(.boot2));
    } > BOOT2
} INSERT BEFORE .text;
/* Keep Embassy's core-1 pause/resume ISR executable while core 0 programs
   flash with XIP disabled. cortex-m-rt copies this section with .data. */
SECTIONS {
    .flash_lockout : ALIGN(4) {
        KEEP(*(.text.SIO_IRQ_PROC1));
        . = ALIGN(4);
    } > RAM AT> FLASH
} INSERT AFTER .data;
ASSERT(SIO_IRQ_PROC1 >= ORIGIN(RAM) && SIO_IRQ_PROC1 < ORIGIN(RAM) + LENGTH(RAM),
       "flash lockout ISR must run from SRAM");
