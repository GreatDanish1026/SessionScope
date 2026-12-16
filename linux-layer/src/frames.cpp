// sessionscope-frames: reads the layer's shared memory and prints each game's
// frame rate once a second. A test tool for the prototype, and the model for
// SessionScope's own reader.
//
// usage: sessionscope-frames          (every game with the layer, until Ctrl+C)
//        sessionscope-frames --once   (one reading after a second, then exit)

#include <dirent.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <map>
#include <string>
#include <vector>

#include "shm.h"

namespace {

struct Reader {
    ss::Header* h = nullptr;
    size_t size = 0;
    uint64_t seen = 0;
    int idle = 0;  // seconds in a row without new frames
    std::map<uint32_t, std::vector<double>> intervals;  // per swapchain, this second
};

bool alive(uint32_t pid) {
    return access(("/proc/" + std::to_string(pid)).c_str(), F_OK) == 0;
}

std::string base(const char* path) {
    std::string s(path);
    size_t i = s.find_last_of("/\\");
    return i == std::string::npos ? s : s.substr(i + 1);
}

volatile sig_atomic_t g_stop = 0;

}  // namespace

int main(int argc, char** argv) {
    bool once = argc > 1 && strcmp(argv[1], "--once") == 0;
    signal(SIGINT, [](int) { g_stop = 1; });
    std::map<std::string, Reader> readers;

    while (!g_stop) {
        // Find blocks; drop ones whose game has gone (a crash leaves them).
        if (DIR* d = opendir("/dev/shm")) {
            while (dirent* e = readdir(d)) {
                std::string name = e->d_name;
                if (name.rfind("sessionscope-", 0) != 0 || readers.count(name)) continue;
                int fd = shm_open(("/" + name).c_str(), O_RDONLY, 0);
                if (fd < 0) continue;
                struct stat st;
                if (fstat(fd, &st) != 0 || size_t(st.st_size) < sizeof(ss::Header)) {
                    close(fd);
                    continue;
                }
                void* p = mmap(nullptr, size_t(st.st_size), PROT_READ, MAP_SHARED, fd, 0);
                close(fd);
                if (p == MAP_FAILED) continue;
                auto* h = static_cast<ss::Header*>(p);
                if (memcmp(h->magic, ss::kMagic, 8) != 0 || h->version != ss::kVersion ||
                    size_t(st.st_size) < h->header_size + size_t(h->frame_size) * h->capacity) {
                    munmap(p, size_t(st.st_size));
                    continue;
                }
                // A pid this reader can't see is either a crashed game or a
                // game in a container with its own pid numbers; it is only
                // treated as gone after 3 s without frames (below).
                if (!alive(h->pid)) printf("%s: pid %u not visible from here\n", name.c_str(), h->pid);
                Reader r;
                r.h = h;
                r.size = size_t(st.st_size);
                r.seen = h->written.load(std::memory_order_acquire);
                printf("%s: pid %u, exe %s, argv0 %s, SteamAppId %s, %ux%u present mode %u\n", name.c_str(), h->pid,
                       h->exe, h->argv0, h->steam_app_id[0] ? h->steam_app_id : "-", h->width, h->height,
                       h->present_mode);
                readers[name] = r;
            }
            closedir(d);
        }

        usleep(1000000);

        for (auto it = readers.begin(); it != readers.end();) {
            Reader& r = it->second;
            const auto* frames = reinterpret_cast<const ss::Frame*>(reinterpret_cast<const char*>(r.h) + r.h->header_size);
            uint64_t written = r.h->written.load(std::memory_order_acquire);
            uint64_t from = std::max(r.seen, written > r.h->capacity ? written - r.h->capacity : 0);
            std::vector<ss::Frame> got;
            for (uint64_t i = from; i < written; ++i) got.push_back(frames[i % r.h->capacity]);
            uint64_t after = r.h->written.load(std::memory_order_acquire);
            uint64_t safe = after > r.h->capacity ? after - r.h->capacity : 0;  // older may be torn
            if (safe > from) got.erase(got.begin(), got.begin() + long(std::min<uint64_t>(safe - from, got.size())));
            r.seen = written;

            r.intervals.clear();
            std::map<uint32_t, uint64_t> last;
            for (auto& f : got) {
                auto l = last.find(f.swapchain);
                if (l != last.end()) r.intervals[f.swapchain].push_back(double(f.present_ns - l->second) / 1e6);
                last[f.swapchain] = f.present_ns;
            }
            // The busiest swapchain this second, as SessionScope does on Windows.
            uint32_t best = 0;
            size_t most = 0;
            for (auto& [id, v] : r.intervals)
                if (v.size() > most) most = v.size(), best = id;
            if (most > 0) {
                auto v = r.intervals[best];
                std::sort(v.begin(), v.end());
                double sum = 0;
                for (double x : v) sum += x;
                printf("%-24s %6.1f fps  avg %6.2f ms  max %7.2f ms  (%zu frames, swapchain %u)\n", base(r.h->argv0).c_str(),
                       1000.0 * double(v.size()) / sum, sum / double(v.size()), v.back(), v.size(), best);
            } else {
                printf("%-24s no frames\n", base(r.h->argv0).c_str());
            }
            fflush(stdout);

            r.idle = got.empty() ? r.idle + 1 : 0;
            if (!alive(r.h->pid) && r.idle >= 3) {
                printf("%s: game exited\n", it->first.c_str());
                munmap(r.h, r.size);
                shm_unlink(("/" + it->first).c_str());  // left behind by a crash
                it = readers.erase(it);
            } else {
                ++it;
            }
        }
        if (once) break;
    }
    return 0;
}
