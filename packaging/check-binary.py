#!/usr/bin/env python3
"""Static checks of a binary that CI cannot fully trust a test run for.

    packaging/check-binary.py <platform> <path to binary>

mac-arm64  No Mac runs it in CI (it is cross-compiled on Linux). Checks that
           it is an arm64 executable for macOS 11.0 or later, carries the
           code signature Apple silicon needs before it runs anything, and
           links only libraries that come with macOS.
win-*      The Windows runner may have DLLs on its PATH that users don't
           (Git for Windows ships MinGW runtime DLLs). Checks the machine
           type and that every imported DLL comes with Windows.

Used by build.yml. Needs nothing but Python 3.
"""

import struct
import sys

MACOS_MINIMUM = (11, 0)
# What NanoCloud's Windows builds import today. A new entry is fine if it is
# part of Windows; add it here.
WINDOWS_DLLS = {
    "advapi32.dll", "bcrypt.dll", "bcryptprimitives.dll", "crypt32.dll",
    "kernel32.dll", "msvcrt.dll", "ntdll.dll", "userenv.dll", "ws2_32.dll",
}
PE_MACHINES = {"win-x64": 0x8664, "win-arm64": 0xAA64}


def fail(message):
    sys.exit(f"FAIL: {message}")


def check_mac(data):
    magic, cputype, _, filetype, ncmds = struct.unpack_from("<IiiII", data, 0)
    if magic != 0xFEEDFACF or cputype != 0x0100000C or filetype != 2:
        fail("not an arm64 Mach-O executable")
    minos, signed, dylibs = None, False, []
    offset = 32
    for _ in range(ncmds):
        cmd, size = struct.unpack_from("<II", data, offset)
        if cmd == 0x32:  # LC_BUILD_VERSION
            version = struct.unpack_from("<I", data, offset + 12)[0]
            minos = (version >> 16, (version >> 8) & 0xFF)
        elif cmd == 0x1D:  # LC_CODE_SIGNATURE
            dataoff = struct.unpack_from("<I", data, offset + 8)[0]
            signed = struct.unpack_from(">I", data, dataoff)[0] == 0xFADE0CC0
        elif cmd == 0xC:  # LC_LOAD_DYLIB
            name = offset + struct.unpack_from("<I", data, offset + 8)[0]
            dylibs.append(data[name:data.index(b"\0", name)].decode())
        offset += size
    if minos is None or minos > MACOS_MINIMUM:
        fail(f"needs macOS {minos}, expected {MACOS_MINIMUM} (MACOSX_DEPLOYMENT_TARGET)")
    if not signed:
        fail("no code signature: Apple silicon refuses to run it")
    print(f"ok: arm64, macOS {minos[0]}.{minos[1]}+, signed")
    for dylib in dylibs:
        if not dylib.startswith(("/usr/lib/", "/System/Library/")):
            fail(f"links {dylib}, which does not come with macOS")
    print("ok: links", " ".join(dylibs))


def check_windows(data, machine):
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0" or struct.unpack_from("<H", data, pe + 4)[0] != machine:
        fail(f"not a PE executable for machine {machine:#x}")
    sections, optional_size = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    optional = pe + 24
    if struct.unpack_from("<H", data, optional)[0] != 0x20B:
        fail("not a 64-bit (PE32+) executable")
    table = [struct.unpack_from("<IIII", data, optional + optional_size + 40 * i + 8) for i in range(sections)]

    def file_offset(rva):
        for vsize, address, rawsize, raw in table:
            if address <= rva < address + max(vsize, rawsize):
                return rva - address + raw
        fail(f"address {rva:#x} is in no section")

    imports = file_offset(struct.unpack_from("<I", data, optional + 112 + 8)[0])
    dlls = set()
    while name := struct.unpack_from("<5I", data, imports)[3]:
        start = file_offset(name)
        dlls.add(data[start:data.index(b"\0", start)].decode().lower())
        imports += 20
    for dll in dlls:
        if dll not in WINDOWS_DLLS and not dll.startswith("api-ms-win-"):
            fail(f"imports {dll}, which does not come with Windows")
    print("ok: imports", " ".join(sorted(dlls)))


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    platform, path = sys.argv[1:]
    if platform != "mac-arm64" and platform not in PE_MACHINES:
        fail(f"nothing to check for {platform}")
    with open(path, "rb") as f:
        data = f.read()
    if platform == "mac-arm64":
        check_mac(data)
    else:
        check_windows(data, PE_MACHINES[platform])


main()
