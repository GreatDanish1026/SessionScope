// Small log beside SessionScope's own: %LOCALAPPDATA%\com.greatdanish.sessionscope\overlay-<pid>.log
// (or SESSIONSCOPE_DATA_DIR when set, for test copies). Lines are flushed as written.
#pragma once
#include <windows.h>
#include <cstdarg>
#include <cstdio>
#include <mutex>

inline FILE*& LogFile() {
    static FILE* f = nullptr;
    return f;
}

inline void LogOpen(const wchar_t* given = nullptr) {
    wchar_t dir[MAX_PATH] = {};
    if (given && given[0]) {
        wcsncpy_s(dir, given, _TRUNCATE);
    } else if (!GetEnvironmentVariableW(L"SESSIONSCOPE_DATA_DIR", dir, MAX_PATH)) {
        if (!GetEnvironmentVariableW(L"LOCALAPPDATA", dir, MAX_PATH)) return;
        wcscat_s(dir, L"\\com.greatdanish.sessionscope");
    }
    wchar_t path[MAX_PATH];
    swprintf_s(path, L"%s\\overlay-%lu.log", dir, GetCurrentProcessId());
    _wfopen_s(&LogFile(), path, L"w");
}

inline void Log(const char* fmt, ...) {
    static std::mutex m;
    std::lock_guard<std::mutex> lock(m);
    FILE* f = LogFile();
    if (!f) return;
    SYSTEMTIME t;
    GetLocalTime(&t);
    fprintf(f, "%02d:%02d:%02d.%03d  ", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
    va_list a;
    va_start(a, fmt);
    vfprintf(f, fmt, a);
    va_end(a);
    fputc('\n', f);
    fflush(f);
}
