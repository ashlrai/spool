"""Create new, user-owned objects in the Windows storage tests' temporary home.

An elevated runner can default to a group owner. Production requires the
actual user's SID even on that runner. Supply it at creation, without changing
the token, the inherited access rules, or the owner of any existing object.
"""

import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import re
import sys


class Attributes(c.Structure):
    _fields_ = [("length", w.DWORD), ("descriptor", w.LPVOID), ("inherit", w.BOOL)]


kernel = c.WinDLL("kernel32", use_last_error=True)
security = c.WinDLL("advapi32", use_last_error=True)
kernel.GetCurrentProcess.restype = w.HANDLE
kernel.CloseHandle.argtypes = [w.HANDLE]
kernel.CreateDirectoryW.argtypes = [w.LPCWSTR, c.POINTER(Attributes)]
kernel.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, c.POINTER(Attributes),
                               w.DWORD, w.DWORD, w.HANDLE]
kernel.CreateFileW.restype = w.HANDLE
security.OpenProcessToken.argtypes = [w.HANDLE, w.DWORD, w.LPVOID]
security.GetTokenInformation.argtypes = [w.HANDLE, c.c_int, w.LPVOID, w.DWORD, w.LPVOID]
security.InitializeSecurityDescriptor.argtypes = [w.LPVOID, w.DWORD]
security.SetSecurityDescriptorOwner.argtypes = [w.LPVOID, w.LPVOID, w.BOOL]


def check(ok):
    if not ok:
        raise c.WinError(c.get_last_error())


def create(path, directory=False):
    if not path.parent.exists():
        create(path.parent, directory=True)
    token = w.HANDLE()
    check(security.OpenProcessToken(kernel.GetCurrentProcess(), 8, c.byref(token)))  # TOKEN_QUERY
    try:
        user, size = c.create_string_buffer(512), w.DWORD()
        check(security.GetTokenInformation(token, 1, user, len(user), c.byref(size)))  # TokenUser
    finally:
        kernel.CloseHandle(token)
    # Absolute SECURITY_DESCRIPTOR, revision 1. TokenUser starts with the SID pointer.
    descriptor = c.create_string_buffer(64)
    check(security.InitializeSecurityDescriptor(descriptor, 1))
    check(security.SetSecurityDescriptorOwner(descriptor, w.LPVOID.from_buffer(user), False))
    attributes = Attributes(c.sizeof(Attributes), c.addressof(descriptor), False)
    if directory:
        check(kernel.CreateDirectoryW(str(path), c.byref(attributes)))
    else:
        # CREATE_NEW refuses to open or relabel any existing file.
        handle = kernel.CreateFileW(str(path), 0, 0, c.byref(attributes), 1, 0x80, None)
        check(handle != w.HANDLE(-1).value)
        kernel.CloseHandle(handle)


if __name__ == "__main__":
    # Rust supplies only a fixture name, with its fresh tempdir as cwd.
    if len(sys.argv) != 2 or not re.fullmatch(r"providers-[a-f0-9]{64}-[a-f0-9]{64}\.json", sys.argv[1]):
        sys.exit(2)
    root = Path.cwd() / ".spool"
    create(root, directory=True)
    snapshot = root / "inventory" / sys.argv[1]
    create(snapshot)
    create(snapshot.with_suffix(".lock"))
