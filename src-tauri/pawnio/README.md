# PawnIO modules

Signed modules from [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules)
by namazso, licensed LGPL-2.1-or-later (see the COPYING file in that
repository). They are used unmodified by `sessionscope-sensors.exe` to read
the CPU temperature through the PawnIO driver:

- `AMDFamily17.bin`: AMD Zen (family 17h and later), Tctl and CCD temperatures over SMN
- `IntelMSR.bin`: Intel, package temperature from MSRs

The PawnIO driver itself is installed separately (https://pawnio.eu).
