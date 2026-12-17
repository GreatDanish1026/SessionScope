// The in-game overlay's look, drawn with Dear ImGui's draw lists. A port of
// src/overlay/OverlayPanel.jsx: same layouts (one-line bar, card), sizes in the page's CSS pixels
// times the display scale, outlined text, metric colours, frame-time graph. Keep the two in step.
// Shared by the Windows DLL (Direct3D) and the Linux Vulkan layer.
#include "draw.h"

#ifdef _WIN32
#include <windows.h>
#endif
#include <algorithm>
#include <cfloat>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

#include "imgui.h"
#include "imgui_internal.h"  // ImTextCharFromUtf8, the draw list's white pixel

namespace {

using namespace shared;

ImFont* g_regular = nullptr;
ImFont* g_semibold = nullptr;
ImFont* g_bold = nullptr;

// Colours (sRGB, as in the page).
constexpr ImU32 kWhite = IM_COL32(255, 255, 255, 255);
constexpr ImU32 kFps = IM_COL32(0x5a, 0xae, 0xff, 255);
constexpr ImU32 kFrame = IM_COL32(0xf8, 0x6a, 0x2b, 255);
constexpr ImU32 kGpu = IM_COL32(0x12, 0xb8, 0x93, 255);
constexpr ImU32 kCpu = IM_COL32(0xf0, 0x4f, 0x95, 255);
constexpr ImU32 kVram = IM_COL32(0x9a, 0x80, 0xfb, 255);
constexpr ImU32 kRam = IM_COL32(0x22, 0xb8, 0x45, 255);
constexpr ImU32 kWarn = IM_COL32(0xfb, 0xb3, 0x15, 255);
constexpr ImU32 kSpike = IM_COL32(0xff, 0x5c, 0x5c, 255);

// One CSS pixel of the page, in back-buffer pixels.
float g_px = 1.0f;

// ---------------------------------------------------------------- text
struct Style {
    ImFont* font;
    float size;      // CSS px
    ImU32 color = kWhite;
    float tracking = 0;  // letter spacing, em
    bool upper = false;
};

// ImGui sizes a font by its line height (ascent - descent); CSS font-size is the em square, ~25%
// smaller for Segoe UI (~21% for Inter). Each font's line height in ems, from its 'head' and
// 'hhea' tables (as stb_truetype reads them), turns the page's CSS sizes into ImGui sizes.
struct EmScale { ImFont* font; float scale; };
EmScale g_em[3] = {};

// `b`: the font file, or at least its start (the table directory and both tables' fields are there).
float LineHeightInEms(const unsigned char* b, size_t size) {
    if (!b) return 1.0f;
    auto u16 = [&](size_t o) { return o + 2 <= size ? unsigned(b[o] << 8 | b[o + 1]) : 0u; };
    auto u32 = [&](size_t o) { return o + 4 <= size ? (u16(o) << 16 | u16(o + 2)) : 0u; };
    unsigned upem = 0;
    int ascent = 0, descent = 0;
    const unsigned tables = u16(4);
    for (unsigned i = 0; i < tables; ++i) {
        const size_t rec = 12 + size_t(i) * 16;
        const unsigned tag = u32(rec), off = u32(rec + 8);
        if (tag == 0x68656164) upem = u16(off + 18);                                   // 'head'
        if (tag == 0x68686561) { ascent = int16_t(u16(off + 4)); descent = int16_t(u16(off + 6)); }  // 'hhea'
    }
    if (!upem || ascent - descent <= 0) return 1.0f;
    return float(ascent - descent) / float(upem);
}

// ImGui font size (back-buffer px) for a style's CSS size.
float FontPx(const Style& st) {
    for (auto& e : g_em)
        if (e.font == st.font) return st.size * g_px * e.scale;
    return st.size * g_px;
}

std::string Upper(const char* s) {
    std::string out(s);
    for (auto& c : out) if (c >= 'a' && c <= 'z') c = char(c - 32);
    return out;
}

// Width of a run in back-buffer px.
float TextWidth(const Style& st, const std::string& text) {
    const float size = FontPx(st);
    const float em = st.size * g_px;
    if (st.tracking == 0) return st.font->CalcTextSizeA(size, FLT_MAX, 0, text.c_str()).x;
    float w = 0;
    const char* p = text.c_str();
    const char* end = p + text.size();
    int n = 0;
    while (p < end) {
        unsigned c = 0;
        const int len = ImTextCharFromUtf8(&c, p, end);
        w += st.font->CalcTextSizeA(size, FLT_MAX, 0, p, p + len).x;
        p += len;
        ++n;
    }
    return w + st.tracking * em * float(std::max(0, n - 1));
}

// Text with the page's outline (2px black stroke behind the fill) and soft drop shadow.
void DrawText(ImDrawList* dl, ImVec2 pos, const Style& st, const std::string& text) {
    const float size = FontPx(st);
    const float em = st.size * g_px;
    auto run = [&](ImVec2 at, ImU32 col) {
        if (st.tracking == 0) {
            dl->AddText(st.font, size, at, col, text.c_str());
            return;
        }
        const char* p = text.c_str();
        const char* end = p + text.size();
        while (p < end) {
            unsigned c = 0;
            const int len = ImTextCharFromUtf8(&c, p, end);
            dl->AddText(st.font, size, at, col, p, p + len);
            at.x += st.font->CalcTextSizeA(size, FLT_MAX, 0, p, p + len).x + st.tracking * em;
            p += len;
        }
    };
    const float o = std::max(1.0f, 1.0f * g_px);
    run(ImVec2(pos.x, pos.y + 1.0f * g_px), IM_COL32(0, 0, 0, 90));  // shadow
    static const float kDirs[8][2] = {{-1, 0}, {1, 0}, {0, -1}, {0, 1}, {-0.7f, -0.7f}, {0.7f, -0.7f}, {-0.7f, 0.7f}, {0.7f, 0.7f}};
    for (auto& d : kDirs) run(ImVec2(pos.x + d[0] * o, pos.y + d[1] * o), IM_COL32(0, 0, 0, 200));
    run(pos, st.color);
}

std::string Num(float v, int digits = 0) {
    if (std::isnan(v)) return "\xE2\x80\x94";  // em dash
    char buf[32];
    snprintf(buf, sizeof(buf), "%.*f", digits, double(v));
    return buf;
}

std::string Gb(float mb) { return std::isnan(mb) ? "\xE2\x80\x94" : Num(mb / 1024.0f, 1); }

// ---------------------------------------------------------------- inline items
// A horizontal run of items, measured first, then drawn at a position.
struct Item {
    enum Kind { Text, Dot, Grad, Sep, Bar, Graph, Gap } kind;
    Style st{};
    std::string text;
    ImU32 color = 0;
    float value = 0;      // bar: percent
    float w = 0, h = 0;   // CSS px for fixed-size items
    int frames = 0;       // graph: newest N frames
    float min_w = 0;      // CSS px: text column width (w-9): the text may overflow it, like the page's
    bool joins = false;      // a unit inside its number's span: shares the number's baseline
    float shrink_basis = 0;  // CSS px: flex-basis when the row must shrink (0 = does not shrink)
    float shrink_floor = 0;  // CSS px: smallest size when shrinking
    bool right = false;   // text right-aligned in its min width
};

struct Row {
    std::vector<Item> items;
    float gap = 0;  // CSS px between items
};

float ItemWidth(const Item& it) {
    switch (it.kind) {
    case Item::Text: return it.min_w > 0 ? it.min_w * g_px : TextWidth(it.st, it.text);
    case Item::Gap: return it.w * g_px;
    default: return it.w * g_px;
    }
}

float RowWidth(const Row& r) {
    float w = 0;
    for (size_t i = 0; i < r.items.size(); ++i) w += ItemWidth(r.items[i]) + (i ? r.gap * g_px : 0);
    return w;
}

void DrawGraph(ImDrawList* dl, ImVec2 a, float w, float h, const Block& d, int count);

// Draws a row with its items vertically centred on `mid_y`; text items sit on a common baseline.
void DrawRow(ImDrawList* dl, const Row& r, float x, float mid_y, const Block& d) {
    // As the page's items-center: each text is centred on its own line box, so its baseline is
    // half its (ascent - descent) below the middle; a unit shares its number's baseline.
    float baseline = mid_y;
    for (size_t i = 0; i < r.items.size(); ++i) {
        const Item& it = r.items[i];
        const float iw = ItemWidth(it);
        switch (it.kind) {
        case Item::Text: {
            ImFontBaked* baked = it.st.font->GetFontBaked(FontPx(it.st));
            if (!it.joins) baseline = mid_y + (baked->Ascent + baked->Descent) * 0.5f;
            const float tx = it.right ? x + iw - TextWidth(it.st, it.text) : x;
            DrawText(dl, ImVec2(tx, baseline - baked->Ascent), it.st, it.text);
            break;
        }
        case Item::Dot: {
            const float rad = it.w * 0.5f * g_px;
            const ImVec2 c(x + rad, mid_y);
            dl->AddCircleFilled(c, rad + 1.5f * g_px, IM_COL32(0, 0, 0, 153));
            dl->AddCircleFilled(c, rad, it.color);
            break;
        }
        case Item::Grad: {  // the brand dot: blue -> violet -> pink, diagonal
            const float s = it.w * g_px;
            const ImVec2 c(x + s * 0.5f, mid_y);
            dl->AddCircleFilled(c, s * 0.5f + 1.0f * g_px, IM_COL32(0, 0, 0, 140));
            const int v0 = dl->VtxBuffer.Size;
            dl->AddCircleFilled(c, s * 0.5f, kWhite, 16);
            ImGui::ShadeVertsLinearColorGradientKeepAlpha(dl, v0, dl->VtxBuffer.Size, ImVec2(c.x - s * 0.5f, c.y - s * 0.5f),
                                                          ImVec2(c.x + s * 0.5f, c.y + s * 0.5f), IM_COL32(0x3b, 0x9c, 0xff, 255),
                                                          IM_COL32(0xf0, 0x4f, 0x95, 255));
            break;
        }
        case Item::Sep: {
            const float sw = 2 * g_px, sh = 14 * g_px;
            const ImVec2 p0(x, mid_y - sh * 0.5f), p1(x + sw, mid_y + sh * 0.5f);
            dl->AddRectFilled(ImVec2(p0.x - g_px, p0.y - g_px), ImVec2(p1.x + g_px, p1.y + g_px), IM_COL32(0, 0, 0, 217), 2 * g_px);
            dl->AddRectFilled(p0, p1, kWhite, g_px);
            break;
        }
        case Item::Bar: {
            const float bw = it.w * g_px, bh = 5 * g_px;
            const ImVec2 p0(x, mid_y - bh * 0.5f), p1(x + bw, mid_y + bh * 0.5f);
            dl->AddRectFilled(ImVec2(p0.x - g_px, p0.y - g_px), ImVec2(p1.x + g_px, p1.y + g_px), IM_COL32(255, 255, 255, 31), bh);
            dl->AddRectFilled(p0, p1, IM_COL32(0, 0, 0, 140), bh);
            const float pct = std::isnan(it.value) ? 0 : std::clamp(it.value, 0.0f, 100.0f);
            if (pct > 0) dl->AddRectFilled(p0, ImVec2(p0.x + bw * pct / 100.0f, p1.y), it.color, bh);
            break;
        }
        case Item::Graph:
            DrawGraph(dl, ImVec2(x, mid_y - it.h * g_px * 0.5f), it.w * g_px, it.h * g_px, d, it.frames);
            break;
        default:
            break;
        }
        x += iw + r.gap * g_px;
    }
}

float RowHeight(const Row& r) {
    float h = 0;
    for (auto& it : r.items) {
        if (it.kind == Item::Text) {
            h = std::max(h, 1.5f * it.st.size * g_px);  // the page's line-height
        } else {
            if (it.kind == Item::Gap) continue;
            h = std::max(h, (it.kind == Item::Sep ? 14 : it.h > 0 ? it.h : it.w) * g_px);
        }
    }
    return h;
}

// ---------------------------------------------------------------- builders
Style Semibold(float size, ImU32 c = kWhite) { return Style{g_semibold, size, c}; }
Style Label() { return Style{g_bold, 10, kWhite, 0.08f, true}; }
Style UnitStyle() { return Style{g_semibold, 10, kWhite}; }
Item TextItem(Style st, std::string text);
// The page's <Unit> inside a number's span.
Item UnitItem(const char* text) { Item u = TextItem(UnitStyle(), text); u.joins = true; return u; }

Item TextItem(Style st, std::string text) {
    Item it{Item::Text};
    if (st.upper) text = Upper(text.c_str());
    it.st = st;
    it.text = std::move(text);
    return it;
}
Item DotItem(ImU32 c) { Item it{Item::Dot}; it.color = c; it.w = 8; return it; }
Item SepItem() { Item it{Item::Sep}; it.w = 2; return it; }
Item GapItem(float w) { Item it{Item::Gap}; it.w = w; return it; }
Item BarItem(float v, ImU32 c, float w = 54) { Item it{Item::Bar}; it.value = v; it.color = c; it.w = w; it.h = 5; return it; }
Item GradItem() { Item it{Item::Grad}; it.w = 6; return it; }

// "9.3 / 16" + GB, as Memory() in the page: total whole GB from 10 GB up. `tight` drops the
// spaces around the slash, for a row that would not fit otherwise.
void MemoryItems(std::vector<Item>& out, float used, float total, float size, bool unit_gap = true, bool tight = false) {
    std::string s = Gb(used);
    if (!std::isnan(total)) {
        const float t = total / 1024.0f;
        s += (tight ? "/" : " / ") + (t >= 10 ? Num(std::round(t)) : Num(t, 1));
    }
    out.push_back(TextItem(Semibold(size), s));
    if (unit_gap) out.push_back(GapItem(2));
    out.push_back(UnitItem("GB"));
}

// Truncates to fit `max_w` back-buffer px with an ellipsis.
std::string Fit(const Style& st, std::string text, float max_w) {
    if (TextWidth(st, text) <= max_w) return text;
    while (!text.empty() && TextWidth(st, text + "\xE2\x80\xA6") > max_w) {
        do text.pop_back(); while (!text.empty() && (text.back() & 0xC0) == 0x80);
        if (!text.empty() && (unsigned char)text.back() >= 0xC0) text.pop_back();
    }
    return text + "\xE2\x80\xA6";
}

std::string GameName(const Block& d) {
    std::string s(d.name, strnlen(d.name, sizeof(d.name)));
    return s;
}

// One line: the compact layout and every center position.
Row CompactRow(const Block& d, bool centered) {
    Row r;
    r.gap = 12;
    auto& v = d.values;
    if (centered) {
        Style name = Style{g_bold, 10, kWhite, 0.12f, true};
        r.items.push_back(GradItem());
        r.items.push_back(TextItem(name, Fit(name, Upper(GameName(d).c_str()), 192 * g_px)));
        r.items.push_back(SepItem());
    }
    // FPS
    r.items.push_back(TextItem(Semibold(17), Num(v[Fps])));
    r.items.push_back(TextItem(Style{g_bold, 10, kFps, 0.05f}, "FPS"));
    // ms
    r.items.push_back(TextItem(Semibold(13), Num(v[FrameMs], 1)));
    r.items.push_back(TextItem(UnitStyle(), "ms"));  // a flex item of its own on the page
    if (d.show & Lows) {
        r.items.push_back(TextItem(Label(), "1%"));
        r.items.push_back(TextItem(Semibold(13), Num(v[Low1])));
    }
    if (d.show & Graph) {
        Item g{Item::Graph};
        g.w = 84; g.h = 20; g.frames = 90;
        r.items.push_back(g);
    }
    if (d.show & Gpu) {
        r.items.push_back(SepItem());
        r.items.push_back(DotItem(kGpu));
        r.items.push_back(TextItem(Label(), "GPU"));
        r.items.push_back(TextItem(Semibold(13), Num(v[GpuPct])));
        r.items.push_back(UnitItem("%"));
        r.items.push_back(TextItem(Semibold(13), Num(v[GpuTemp])));
        r.items.push_back(UnitItem("\xC2\xB0" "C"));
    }
    if (d.show & Cpu) {
        r.items.push_back(SepItem());
        r.items.push_back(DotItem(kCpu));
        r.items.push_back(TextItem(Label(), "CPU"));
        r.items.push_back(TextItem(Semibold(13), Num(v[CpuPct])));
        r.items.push_back(UnitItem("%"));
        if (!std::isnan(v[CpuTemp])) {
            r.items.push_back(TextItem(Semibold(13), Num(v[CpuTemp])));
            r.items.push_back(UnitItem("\xC2\xB0" "C"));
        }
    }
    if (d.show & Memory) {
        r.items.push_back(SepItem());
        r.items.push_back(DotItem(kVram));
        r.items.push_back(TextItem(Label(), "VRAM"));
        std::vector<Item> m;
        MemoryItems(m, v[VramUsedMb], v[VramTotalMb], 13, false);
        for (auto& x : m) r.items.push_back(x);
        r.items.push_back(DotItem(kRam));
        r.items.push_back(TextItem(Label(), "RAM"));
        m.clear();
        MemoryItems(m, v[RamUsedMb], v[RamTotalMb], 13, false);
        for (auto& x : m) r.items.push_back(x);
    }
    return r;
}

// The page's gaps differ inside a segment (6px) and between segments (12px). Rows here carry
// explicit gaps instead: rebuild the compact row with per-item spacing.
Row Spaced(const Row& in) {
    Row out;
    out.gap = 0;
    for (size_t i = 0; i < in.items.size(); ++i) {
        const Item& it = in.items[i];
        if (i) {
            const Item& prev = in.items[i - 1];
            float g = 6;  // within a segment
            const bool unit = it.kind == Item::Text && it.st.font == g_semibold && it.st.size == 10;  // ms / GB units
            const bool fps_label = it.kind == Item::Text && it.text == "FPS";
            if (unit) g = it.joins ? 2.0f : 8.0f;  // compact "ms" is its own flex item: gap-1.5 + ml-0.5
            else if (fps_label) g = 6;
            else if (it.kind == Item::Sep || prev.kind == Item::Sep) g = 12;
            else if (it.kind == Item::Dot && prev.kind != Item::Sep) g = 12;  // RAM after VRAM
            else if (it.kind == Item::Graph) g = 12;
            else if (prev.kind == Item::Text && prev.text == "FPS") g = 12;
            else if (prev.kind == Item::Text && prev.text == "ms" && prev.st.size == 10) g = 12;
            else if (it.kind == Item::Text && it.st.upper && it.text == "1%") g = 12;
            out.items.push_back(GapItem(g));
        }
        out.items.push_back(it);
    }
    return out;
}

// ---------------------------------------------------------------- graph
void DrawGraph(ImDrawList* dl, ImVec2 a, float w, float h, const Block& d, int count) {
    const int total = int(std::min<uint32_t>(d.frame_count, kFrames));
    const int n = std::min(total, count);
    if (n < 2) return;
    const float* f = d.frames + (total - n);
    std::vector<float> sorted(f, f + n);
    std::sort(sorted.begin(), sorted.end());
    const float mid = sorted[n / 2];
    const float top = std::max(mid * 2.5f, 10.0f);
    const float pad = 2 * g_px;
    auto X = [&](int i) { return a.x + float(i) / float(n - 1) * w; };
    auto Y = [&](float ms) { return a.y + pad + (h - pad * 2) * (1 - std::min(ms, top) / top); };

    // Median guide (dashed).
    const float gy = Y(mid);
    for (float x = 0; x < w; x += 7 * g_px)
        dl->AddLine(ImVec2(a.x + x, gy), ImVec2(a.x + std::min(x + 3 * g_px, w), gy), IM_COL32(255, 255, 255, 46), g_px);

    // Soft fill under the line: orange fading to nothing at the bottom.
    for (int i = 0; i + 1 < n; ++i) {
        const ImVec2 p0(X(i), Y(f[i])), p1(X(i + 1), Y(f[i + 1]));
        const float bottom = a.y + h;
        auto col = [&](float y) { return IM_COL32(0xf8, 0x6a, 0x2b, int(71 * std::clamp((bottom - y) / h, 0.0f, 1.0f))); };
        dl->PrimReserve(6, 4);
        const ImVec2 uv = dl->_Data->TexUvWhitePixel;
        const ImDrawIdx base = ImDrawIdx(dl->_VtxCurrentIdx);
        dl->PrimWriteVtx(p0, uv, col(p0.y));
        dl->PrimWriteVtx(p1, uv, col(p1.y));
        dl->PrimWriteVtx(ImVec2(p1.x, bottom), uv, IM_COL32(0xf8, 0x6a, 0x2b, 0));
        dl->PrimWriteVtx(ImVec2(p0.x, bottom), uv, IM_COL32(0xf8, 0x6a, 0x2b, 0));
        dl->PrimWriteIdx(base); dl->PrimWriteIdx(ImDrawIdx(base + 1)); dl->PrimWriteIdx(ImDrawIdx(base + 2));
        dl->PrimWriteIdx(base); dl->PrimWriteIdx(ImDrawIdx(base + 2)); dl->PrimWriteIdx(ImDrawIdx(base + 3));
    }
    // Dark halo, then the line.
    std::vector<ImVec2> pts(n);
    for (int i = 0; i < n; ++i) pts[i] = ImVec2(X(i), Y(f[i]));
    // Segments with round joins: AddPolyline's mitred joins stick out far past a sharp spike.
    auto stroke = [&](ImU32 c, float t) {
        for (int i = 0; i + 1 < n; ++i) dl->AddLine(pts[i], pts[i + 1], c, t);
        for (int i = 1; i + 1 < n; ++i) dl->AddCircleFilled(pts[i], t * 0.5f, c, 8);
    };
    stroke(IM_COL32(0, 0, 0, 153), 4 * g_px);
    stroke(kFrame, 2 * g_px);
    // Spikes.
    for (int i = 0; i < n; ++i)
        if (f[i] > mid * 2.5f && f[i] > mid + 10) {
            dl->AddCircleFilled(pts[i], 4 * g_px, IM_COL32(0, 0, 0, 179));
            dl->AddCircleFilled(pts[i], 2.75f * g_px, kSpike);
        }
}

// ---------------------------------------------------------------- full (card) layout
// The FPS row: the 40px number's 36px line box (leading 0.9) with the 11px "FPS" label on its
// baseline; the label's 1.5 line box reaches below the number's box, so the row is that tall.
float FpsRowHeight() {
    ImFontBaked* bb = g_semibold->GetFontBaked(FontPx(Style{g_semibold, 40}));
    ImFontBaked* lb = g_bold->GetFontBaked(FontPx(Style{g_bold, 11}));
    const float box = 36 * g_px;
    const float baseline = (box - (bb->Ascent - bb->Descent)) * 0.5f + bb->Ascent;
    const float line = 16.5f * g_px;  // 11px x 1.5
    const float label_bottom = baseline - lb->Descent + (line - (lb->Ascent - lb->Descent)) * 0.5f;
    return std::max(box, label_bottom);
}

struct Card {
    std::vector<Row> rows;
    std::vector<float> gaps;  // CSS px before each row
};

// Hardware rows: dot, label column (36px), value column (36px), bar, right-aligned extras.
// A number with its small unit 2px after it (the page's <Unit>), padded to `min_w` CSS px
// (w-9 / w-12 columns), on the left or, for right-aligned columns, before it.
void ValueUnit(std::vector<Item>& out, const std::string& value, const char* unit, float min_w = 0, bool pad_left = false) {
    const Item v = TextItem(Semibold(12), value), u = UnitItem(unit);
    const float w = (ItemWidth(v) + ItemWidth(u)) / g_px + 2;
    const float pad = std::max(0.0f, min_w - w);
    Item gap = GapItem(pad);
    gap.shrink_basis = min_w;  // the column shrinks with the row, down to its text
    if (pad_left && min_w > 0) out.push_back(gap);
    out.push_back(v);
    out.push_back(GapItem(2));
    out.push_back(u);
    if (!pad_left && min_w > 0) out.push_back(gap);
}

// A label in a w-9 column (fixed width; shrinks to its text when the row is full).
Item LabelColumn(const char* text) {
    Item l = TextItem(Label(), text);
    l.min_w = 36;
    l.shrink_basis = 36;
    l.shrink_floor = std::min(36.0f, TextWidth(l.st, l.text) / g_px);
    return l;
}

// flex-shrink: a row wider than `width` CSS px shrinks its shrinkable items in proportion to
// their basis, none below its floor (as the page's flexbox does).
void ShrinkToFit(Row& r, float width) {
    for (int pass = 0; pass < 4; ++pass) {
        const float over = RowWidth(r) / g_px - width;
        if (over <= 0.01f) return;
        float total = 0;
        for (auto& it : r.items) {
            const float size = it.kind == Item::Text ? it.min_w : it.w;
            if (it.shrink_basis > 0 && size > it.shrink_floor) total += it.shrink_basis;
        }
        if (total <= 0) return;
        for (auto& it : r.items) {
            float& size = it.kind == Item::Text ? it.min_w : it.w;
            if (it.shrink_basis > 0 && size > it.shrink_floor)
                size = std::max(it.shrink_floor, size - over * it.shrink_basis / total);
        }
    }
}

// The page's hardware row (flex, gap-2, 232px wide): dot, label (w-9), value (w-9), bar (54px,
// shrinks when the row is full), then the right part (ml-auto) at the right edge. `right` starts
// with the GapItem(-1) marker.
Row HardwareRow(ImU32 color, const char* label, float pct, const std::vector<Item>& right) {
    Row r;
    r.items.push_back(DotItem(color));
    r.items.push_back(GapItem(8));
    r.items.push_back(LabelColumn(label));
    r.items.push_back(GapItem(8));
    ValueUnit(r.items, Num(pct), "%", 36);
    r.items.push_back(GapItem(8));
    Item bar = BarItem(pct, color);
    bar.shrink_basis = 54;
    r.items.push_back(bar);
    r.items.push_back(GapItem(8));
    for (auto& it : right) r.items.push_back(it);
    ShrinkToFit(r, 232);
    return r;
}

}  // namespace

#ifdef _WIN32
// The start of a font file (enough for LineHeightInEms).
static std::vector<unsigned char> FileHead(const wchar_t* path) {
    std::vector<unsigned char> b;
    FILE* f = _wfopen(path, L"rb");
    if (!f) return b;
    b.resize(1 << 16);
    b.resize(fread(b.data(), 1, b.size(), f));
    fclose(f);
    return b;
}
#endif

void DrawSetup(const FontData* fonts) {
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.LogFilename = nullptr;
    io.ConfigFlags |= ImGuiConfigFlags_NoMouse | ImGuiConfigFlags_NoMouseCursorChange | ImGuiConfigFlags_NoKeyboard;
    ImFontConfig cfg;
    cfg.OversampleH = 2;
    ImFont** slots[3] = {&g_regular, &g_semibold, &g_bold};
    float ems[3] = {1.0f, 1.0f, 1.0f};
    if (fonts) {
        cfg.FontDataOwnedByAtlas = false;  // the caller's memory, kept for the process
        for (int i = 0; i < 3; ++i) {
            *slots[i] = fonts[i].data ? io.Fonts->AddFontFromMemoryTTF(const_cast<unsigned char*>(fonts[i].data), int(fonts[i].size), 0.0f, &cfg) : nullptr;
            ems[i] = LineHeightInEms(fonts[i].data, fonts[i].size);
        }
    } else {
#ifdef _WIN32
        const wchar_t* paths[3] = {L"C:\\Windows\\Fonts\\segoeui.ttf", L"C:\\Windows\\Fonts\\seguisb.ttf", L"C:\\Windows\\Fonts\\segoeuib.ttf"};
        const char* narrow[3] = {"C:\\Windows\\Fonts\\segoeui.ttf", "C:\\Windows\\Fonts\\seguisb.ttf", "C:\\Windows\\Fonts\\segoeuib.ttf"};
        for (int i = 0; i < 3; ++i) {
            *slots[i] = io.Fonts->AddFontFromFileTTF(narrow[i], 0.0f, &cfg);
            const std::vector<unsigned char> head = FileHead(paths[i]);
            ems[i] = head.empty() ? 1.0f : LineHeightInEms(head.data(), head.size());
        }
#endif
    }
    if (!g_regular) g_regular = io.Fonts->AddFontDefault();
    if (!g_semibold) g_semibold = g_regular;
    if (!g_bold) g_bold = g_semibold;
    for (int i = 0; i < 3; ++i) g_em[i] = {*slots[i], ems[i]};
}

void DrawFrame(float width, float height, const Block& d) {
    ImGuiIO& io = ImGui::GetIO();
    io.DisplaySize = ImVec2(width, height);
    io.DeltaTime = 1.0f / 60.0f;
    ImGui::NewFrame();

    // CSS px -> back-buffer px: the window overlay's size at Windows' display scale, adjusted
    // when the game renders below the monitor's resolution.
    const float zoom = d.size == 0 ? 0.85f : d.size == 2 ? 1.25f : 1.0f;
    float scale = d.ui_scale > 0 ? d.ui_scale : 1.0f;
    if (d.screen_height > 0) scale *= height / float(d.screen_height);
    else scale = std::max(1.0f, height / 1080.0f);
    g_px = scale * zoom;

    ImDrawList* dl = ImGui::GetForegroundDrawList();
    const bool centered = d.corner == 1 || d.corner == 4;
    const bool inline_layout = centered || d.layout == 1;
    const bool backdrop = d.opacity > 0;
    const float margin = 16 * scale;

    // Content size and draw callback.
    float cw = 0, ch = 0;
    Row line;
    Card card;
    if (inline_layout) {
        line = Spaced(CompactRow(d, centered));
        cw = RowWidth(line);
        ch = RowHeight(line);
    } else {
        auto& v = d.values;
        Style name = Style{g_bold, 10, kWhite, 0.12f, true};
        Row r1;
        r1.items = {GradItem(), GapItem(6), TextItem(name, Fit(name, Upper(GameName(d).c_str()), 220 * g_px))};
        card.rows.push_back(r1);
        card.gaps.push_back(0);
        // FPS block: drawn specially (two text lines on the right).
        card.rows.push_back(Row{});
        card.gaps.push_back(8);
        if (d.show & Graph) {
            Row g;
            Item gi{Item::Graph};
            gi.w = 232; gi.h = 40; gi.frames = kFrames;
            g.items = {gi};
            card.rows.push_back(g);
            card.gaps.push_back(8);
        }
        bool first_hw = true;
        auto hw_gap = [&]() { card.gaps.push_back(first_hw ? 8.0f : 6.0f); first_hw = false; };
        if (d.show & Gpu) {
            std::vector<Item> right{GapItem(-1)};
            ValueUnit(right, Num(v[GpuTemp]), "\xC2\xB0" "C");
            if (!std::isnan(v[GpuPower])) {
                right.push_back(GapItem(8));
                ValueUnit(right, Num(v[GpuPower]), "W", 48, true);
            }
            card.rows.push_back(HardwareRow(kGpu, "GPU", v[GpuPct], right));
            hw_gap();
        }
        if (d.show & Cpu) {
            std::vector<Item> right{GapItem(-1)};
            if (!std::isnan(v[CpuTemp])) {
                ValueUnit(right, Num(v[CpuTemp]), "\xC2\xB0" "C");
                right.push_back(GapItem(8));
                ValueUnit(right, Num(v[CpuMaxCore]), "%", 48, true);
            } else {
                ValueUnit(right, "core " + Num(v[CpuMaxCore]), "%");
            }
            card.rows.push_back(HardwareRow(kCpu, "CPU", v[CpuPct], right));
            hw_gap();
        }
        if (d.show & Memory) {
            // VRAM on the left, RAM pushed to the right edge when drawn, at least 8px apart. Inter
            // (the Linux layer's font) is wider than Segoe UI: a row that would not fit drops the
            // spaces around the slashes, then takes the numbers 1px smaller.
            auto build = [&](bool tight, float size) {
                Row r;
                r.items.push_back(DotItem(kVram));
                r.items.push_back(GapItem(8));
                r.items.push_back(LabelColumn("VRAM"));
                r.items.push_back(GapItem(8));
                MemoryItems(r.items, v[VramUsedMb], v[VramTotalMb], size, true, tight);
                r.items.push_back(GapItem(-1));  // marker: right-aligned group follows
                r.items.push_back(DotItem(kRam));
                r.items.push_back(GapItem(6));
                r.items.push_back(TextItem(Label(), "RAM"));
                r.items.push_back(GapItem(6));
                MemoryItems(r.items, v[RamUsedMb], v[RamTotalMb], size, true, tight);
                ShrinkToFit(r, 232 - 8 - 1);  // the marker counts -1px
                return r;
            };
            auto fits = [&](const Row& r) { return RowWidth(r) / g_px + 8 + 1 <= 232.01f; };
            Row r = build(false, 12);
            if (!fits(r)) r = build(true, 12);
            if (!fits(r)) r = build(true, 11);
            card.rows.push_back(r);
            hw_gap();
        }
        if (d.gpu_limit[0]) {
            Row r;
            r.items.push_back(TextItem(Style{g_semibold, 10, kWarn, 0.05f, true}, std::string("GPU ") + std::string(d.gpu_limit, strnlen(d.gpu_limit, sizeof(d.gpu_limit)))));
            card.rows.push_back(r);
            card.gaps.push_back(8);
        }
        cw = 232 * g_px;
        for (size_t i = 0; i < card.rows.size(); ++i) {
            ch += card.gaps[i] * g_px;
            ch += i == 1 ? FpsRowHeight() : RowHeight(card.rows[i]);
        }
    }

    const float pad_x = (backdrop ? 14 : 4) * g_px;
    const float pad_y = (backdrop ? (inline_layout ? 8 : 12) : 4) * g_px;
    const float bw = cw + pad_x * 2, bh = ch + pad_y * 2;
    float x = margin, y = margin;
    if (d.corner == 1 || d.corner == 4) x = (width - bw) * 0.5f;
    if (d.corner == 2 || d.corner == 5) x = width - bw - margin;
    if (d.corner >= 3) y = height - bh - margin;

    if (backdrop) {
        dl->AddRectFilled(ImVec2(x, y), ImVec2(x + bw, y + bh), IM_COL32(10, 13, 19, int(255 * d.opacity)), 14 * g_px);
        dl->AddRect(ImVec2(x, y), ImVec2(x + bw, y + bh), IM_COL32(255, 255, 255, 20), 14 * g_px, 0, g_px);
    }
    const float cx = x + pad_x;
    float cy = y + pad_y;
    if (inline_layout) {
        DrawRow(dl, line, cx, cy + ch * 0.5f, d);
    } else {
        auto& v = d.values;
        for (size_t i = 0; i < card.rows.size(); ++i) {
            cy += card.gaps[i] * g_px;
            if (i == 1) {
                // Big FPS number with its label on the baseline; frame time and 1% low on the right.
                const float rh = FpsRowHeight();
                Style big = Style{g_semibold, 40, kWhite, -0.025f};  // tracking-tight
                ImFontBaked* bb = g_semibold->GetFontBaked(FontPx(big));
                // CSS puts the baseline half the leading below the box top, plus the ascent.
                const float baseline = cy + (36 * g_px - (bb->Ascent - bb->Descent)) * 0.5f + bb->Ascent;
                const float base = cy + rh;  // the row's bottom (items-end)
                const std::string fps = Num(v[Fps]);
                DrawText(dl, ImVec2(cx, baseline - bb->Ascent), big, fps);
                Style lab = Style{g_bold, 11, kFps, 0.05f};
                ImFontBaked* lb = g_bold->GetFontBaked(FontPx(lab));
                const float fx = cx + TextWidth(big, fps) + 6 * g_px;
                DrawText(dl, ImVec2(fx, baseline - lb->Ascent), lab, "FPS");
                // Right column.
                Row ms;
                ms.items = {TextItem(Semibold(13), Num(v[FrameMs], 1)), GapItem(2), UnitItem("ms")};
                const float right = cx + cw;
                if (d.show & Lows) {
                    Row low;
                    low.items = {TextItem(Semibold(11), "1% low " + Num(v[Low1]))};
                    const float lh = 1.25f * 11 * g_px, mh = 1.25f * 13 * g_px;  // leading-tight
                    DrawRow(dl, ms, right - RowWidth(ms), base - lh - mh * 0.5f, d);
                    DrawRow(dl, low, right - RowWidth(low), base - lh * 0.5f, d);
                } else {
                    const float mh = 1.25f * 13 * g_px;
                    DrawRow(dl, ms, right - RowWidth(ms), base - mh * 0.5f, d);
                }
                cy += rh;
                continue;
            }
            const Row& r = card.rows[i];
            const float rh = RowHeight(r);
            // Split at the right-aligned group (hardware extras / RAM): extras after the bar go right.
            Row left, rightg;
            bool to_right = false;
            for (auto& it : r.items) {
                if (it.kind == Item::Gap && it.w < 0) { to_right = true; continue; }
                if (!to_right && it.right) to_right = true;
                (to_right ? rightg : left).items.push_back(it);
            }
            DrawRow(dl, left, cx, cy + rh * 0.5f, d);
            if (!rightg.items.empty()) DrawRow(dl, rightg, cx + cw - RowWidth(rightg), cy + rh * 0.5f, d);
            cy += rh;
        }
    }
    ImGui::Render();
}

void SampleBlock(Block& out) {
    memset(&out, 0, sizeof(out));
    out.magic = kMagic;
    out.version = kVersion;
    out.flags = Visible;
    out.corner = 0;
    out.size = 1;
    out.layout = 0;
    out.show = Graph | Lows | Gpu | Cpu | Memory;
    out.opacity = 0;
    const float v[kValues] = {119.6f, 8.3f, 96, 91, 66, 312, 48, 71, 77, 14630, 16303, 20580, 65536};
    memcpy(out.values, v, sizeof(v));
    out.frame_count = kFrames;
    for (int i = 0; i < kFrames; ++i)
        out.frames[i] = i == 132 ? 31.0f : i == 64 ? 22.0f : 8.33f + std::sin(i / 7.0f) * 0.35f + float((i * 37) % 11) * 0.04f;
    snprintf(out.name, sizeof(out.name), "%s", "Resonance: A Plague Tale Legacy");
}
