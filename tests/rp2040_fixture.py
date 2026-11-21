# SPDX-License-Identifier: GPL-3.0-or-later
def fix_emulated_core1_irq(chip):
    """Account for rp2040py 1.0.0b2 assigning the core-1 NVIC enable to core 0.

    Embassy's core1_startup enables SIO_IRQ_PROC1 on core 1 after the boot
    handshake. In the pinned native simulator the IRQ is pending on core 1
    when flash is locked, yet core 0 alone has its enable bit. Move the
    observed enable to its hardware bank. The firmware must still acknowledge
    the pause, execute the SPI flash transaction and resume through its ISR.
    """
    sio_proc1 = 1 << 16
    if not (chip.core1.enabled_interrupts & sio_proc1):
        assert chip.core1_running and (chip.core.enabled_interrupts & sio_proc1), (
            "expected SIO_IRQ_PROC1 to have been enabled by core1_startup"
        )
        chip.core1.enabled_interrupts |= sio_proc1
        chip.core.enabled_interrupts &= ~sio_proc1
