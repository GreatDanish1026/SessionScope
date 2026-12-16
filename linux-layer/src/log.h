// The layer's log: ~/.local/state/sessionscope/layer.log (layer.cpp).
#pragma once

namespace ss {
void log_line(const char* fmt, ...) __attribute__((format(printf, 1, 2)));
}
