// Test injector (development only; SessionScope itself loads the DLL from Rust):
//   inject_test.exe <process name or pid> <full path of SessionScopeOverlay.dll>
// Loads the DLL into the process with LoadLibraryW on a remote thread.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <tlhelp32.h>
#include <cstdio>
#include <cwchar>
#include <cwctype>

static DWORD FindPid(const wchar_t* name) {
    HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    PROCESSENTRY32W e{sizeof(e)};
    DWORD pid = 0;
    for (BOOL ok = Process32FirstW(snap, &e); ok && !pid; ok = Process32NextW(snap, &e))
        if (!_wcsicmp(e.szExeFile, name)) pid = e.th32ProcessID;
    CloseHandle(snap);
    return pid;
}

int wmain(int argc, wchar_t** argv) {
    if (argc < 3) { fwprintf(stderr, L"usage: inject_test <name|pid> <dll path>\n"); return 2; }
    DWORD pid = iswdigit(argv[1][0]) ? wcstoul(argv[1], nullptr, 10) : FindPid(argv[1]);
    if (!pid) { fwprintf(stderr, L"process not found\n"); return 1; }
    HANDLE p = OpenProcess(PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_WRITE | PROCESS_VM_READ, FALSE, pid);
    if (!p) { fwprintf(stderr, L"OpenProcess %lu failed: %lu\n", pid, GetLastError()); return 1; }
    const size_t bytes = (wcslen(argv[2]) + 1) * sizeof(wchar_t);
    void* mem = VirtualAllocEx(p, nullptr, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    WriteProcessMemory(p, mem, argv[2], bytes, nullptr);
    auto load = reinterpret_cast<LPTHREAD_START_ROUTINE>(GetProcAddress(GetModuleHandleW(L"kernel32.dll"), "LoadLibraryW"));
    HANDLE t = CreateRemoteThread(p, nullptr, 0, load, mem, 0, nullptr);
    if (!t) { fwprintf(stderr, L"CreateRemoteThread failed: %lu\n", GetLastError()); return 1; }
    WaitForSingleObject(t, 10000);
    DWORD code = 0;
    GetExitCodeThread(t, &code);
    VirtualFreeEx(p, mem, 0, MEM_RELEASE);
    wprintf(L"pid %lu: LoadLibraryW returned %s\n", pid, code ? L"a module" : L"NULL (load failed)");
    CloseHandle(t);
    CloseHandle(p);
    return code ? 0 : 1;
}
