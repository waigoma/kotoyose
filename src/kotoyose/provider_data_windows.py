"""Windows filesystem checks for child-owned provider data."""

import ctypes
from ctypes import wintypes
from functools import cache
import ntpath
import os
from pathlib import Path
import stat
from uuid import UUID


_REPARSE_POINT = 0x400
_SYSTEM = "S-1-5-18"
_ADMINISTRATORS = "S-1-5-32-544"
_PROFILE = UUID("5E6C858F-0E22-4760-9AFE-EA3317B67173")
_LOCAL_APP_DATA = UUID("F1B32785-6FBA-4FCF-9D55-7B8E7F157091")


def _known_folder(folder: UUID) -> Path:
    shell = ctypes.WinDLL("shell32")
    ole = ctypes.WinDLL("ole32")
    lookup = shell.SHGetKnownFolderPath
    lookup.argtypes = [ctypes.c_void_p, wintypes.DWORD, wintypes.HANDLE, ctypes.POINTER(wintypes.LPWSTR)]
    lookup.restype = ctypes.c_long
    ole.CoTaskMemFree.argtypes = [ctypes.c_void_p]
    ole.CoTaskMemFree.restype = None
    guid = (ctypes.c_uint32 * 4).from_buffer_copy(folder.bytes_le)
    result = wintypes.LPWSTR()
    status = lookup(ctypes.byref(guid), 0, None, ctypes.byref(result))
    try:
        if status < 0 or not result.value:
            raise OSError(f"SHGetKnownFolderPath failed (HRESULT 0x{status & 0xFFFFFFFF:08X})")
        return Path(result.value)
    finally:
        ole.CoTaskMemFree(result)


def _account_folder(folder: UUID, key: str) -> Path:
    path = _known_folder(folder)
    value = os.environ.get(key)
    if value is not None and ntpath.normcase(ntpath.normpath(value)) != ntpath.normcase(ntpath.normpath(path)):
        raise ValueError(f"{key} must match the Windows known folder for the current user")
    return path


def account_folders() -> tuple[Path, Path]:
    return _account_folder(_PROFILE, "USERPROFILE"), _account_folder(_LOCAL_APP_DATA, "LOCALAPPDATA")


def checked_path(path: Path, *, directory: bool) -> os.stat_result:
    info = path.lstat()
    matches_type = stat.S_ISDIR if directory else stat.S_ISREG
    if not matches_type(info.st_mode) or getattr(info, "st_file_attributes", 0) & _REPARSE_POINT:
        raise ValueError("provider paths must be ordinary directories or files without reparse points")
    return info


def checked_directory(path: Path, *, create: bool = False) -> Path:
    if not path.is_absolute() or ".." in path.parts:
        raise ValueError("provider directory must be an absolute path without '..'")
    for part in reversed((path, *path.parents)):
        try:
            checked_path(part, directory=True)
        except FileNotFoundError:
            if not create:
                raise
            part.mkdir(exist_ok=True)
            checked_path(part, directory=True)
    return path


def _sid_text(api, local_free, sid) -> str:
    value = wintypes.LPWSTR()
    if not api.ConvertSidToStringSidW(sid, ctypes.byref(value)):
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        return value.value
    finally:
        local_free(ctypes.cast(value, ctypes.c_void_p))


def _token_user(api, kernel):
    handle = wintypes.HANDLE()
    if not api.OpenProcessToken(kernel.GetCurrentProcess(), 0x0008, ctypes.byref(handle)):
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        size = wintypes.DWORD()
        api.GetTokenInformation(handle, 1, None, 0, ctypes.byref(size))
        data = ctypes.create_string_buffer(size.value)
        if not api.GetTokenInformation(handle, 1, data, size, ctypes.byref(size)):
            raise ctypes.WinError(ctypes.get_last_error())
        return _sid_text(api, kernel.LocalFree, ctypes.c_void_p.from_buffer(data))
    finally:
        kernel.CloseHandle(handle)


@cache
def _security_api():
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    api = ctypes.WinDLL("advapi32", use_last_error=True)
    ptr = ctypes.c_void_p
    out = ctypes.POINTER(ptr)
    kernel.GetCurrentProcess.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel.LocalFree.argtypes = [ptr]
    kernel.LocalFree.restype = ptr
    api.GetNamedSecurityInfoW.argtypes = [wintypes.LPWSTR, wintypes.DWORD, wintypes.DWORD, out, out, out, out, out]
    api.GetNamedSecurityInfoW.restype = wintypes.DWORD
    api.OpenProcessToken.argtypes = [wintypes.HANDLE, wintypes.DWORD, out]
    api.GetTokenInformation.argtypes = [wintypes.HANDLE, ctypes.c_int, ptr, wintypes.DWORD, ctypes.POINTER(wintypes.DWORD)]
    api.ConvertSidToStringSidW.argtypes = [ptr, ctypes.POINTER(wintypes.LPWSTR)]
    api.GetAce.argtypes = [ptr, wintypes.DWORD, out]
    return api, kernel


def _check_acl(api, kernel, acl, owner: str) -> None:
    if not acl:
        raise ValueError("provider storage must have an owner-only ACL")
    # ACL.AceCount is a USHORT at offset 4. An ACCESS_ALLOWED_ACE's SID starts at offset 8.
    ace_count = ctypes.c_ushort.from_address(acl.value + 4).value
    for index in range(ace_count):
        ace = ctypes.c_void_p()
        if not api.GetAce(acl, index, ctypes.byref(ace)):
            raise ctypes.WinError(ctypes.get_last_error())
        kind, flags = (ctypes.c_ubyte * 2).from_address(ace.value)
        if kind == 1 or flags & 0x08:  # Deny ACE or INHERIT_ONLY; it grants no access to this object.
            continue
        if kind != 0 or _sid_text(api, kernel.LocalFree, ctypes.c_void_p(ace.value + 8)) not in {
            owner, _SYSTEM, _ADMINISTRATORS,
        }:
            raise ValueError("provider storage ACL grants access outside the current user")


def require_user_owner(path: Path, *, private: bool = False) -> None:
    api, kernel = _security_api()
    user = _token_user(api, kernel)
    owner, acl, descriptor = ctypes.c_void_p(), ctypes.c_void_p(), ctypes.c_void_p()
    flags = 0x01 | (0x04 if private else 0)
    error = api.GetNamedSecurityInfoW(str(path), 1, flags, ctypes.byref(owner), None,
                                     ctypes.byref(acl) if private else None, None, ctypes.byref(descriptor))
    if error:
        raise ctypes.WinError(error)
    try:
        if not owner or _sid_text(api, kernel.LocalFree, owner) != user:
            raise ValueError("provider path must be owned by the current user")
        if private:
            _check_acl(api, kernel, acl, user)
    finally:
        kernel.LocalFree(descriptor)


def storage_directory(path: Path, *, create: bool = False) -> Path:
    profile, local = account_folders()
    if (not profile.is_absolute() or not local.is_relative_to(profile) or local == profile
            or not path.is_relative_to(local) or path == local or ".." in path.parts):
        raise ValueError("Windows provider storage must be below the user's LOCALAPPDATA")
    checked_directory(local)
    for directory in (local, *local.parents):
        if directory.is_relative_to(profile):
            require_user_owner(directory, private=True)
    for directory in reversed((path, *path.parents)):
        if directory == local or not directory.is_relative_to(local):
            continue
        try:
            checked_path(directory, directory=True)
        except FileNotFoundError:
            if not create:
                raise
            directory.mkdir(exist_ok=True)
            checked_path(directory, directory=True)
        require_user_owner(directory, private=True)
    return path


def storage_file(path: Path) -> os.stat_result:
    storage_directory(path.parent)
    info = checked_path(path, directory=False)
    require_user_owner(path, private=True)
    return info


def real_grok_home() -> Path:
    profile = _account_folder(_PROFILE, "USERPROFILE")
    grok = checked_directory(profile / ".grok")
    require_user_owner(profile)
    require_user_owner(grok, private=True)
    return grok
