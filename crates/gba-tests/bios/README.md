# emibios_gba_bios.bin

Canonical emibios GBA BIOS (16384 bytes), sha256
`95e6c8a6c236ed8e2629bdb60bc75791434c4f08ca69ad2305e30ca3f3c29d1b`
(matches `emibios-src/bios.sha256`). Used as the ground-truth oracle for
SWI parity rigs: the handler code at a given BIOS offset is executed on the
native CPU and its register/memory results compared against the native
`svc_call` implementation. Source: LGPL-3.0-or-later (emibios,
https://github.com/emibios/emibios).
