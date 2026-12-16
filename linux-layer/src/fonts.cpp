// The overlay's fonts, built into the layer: Inter Regular, SemiBold and Bold
// (SIL Open Font License 1.1, third_party/inter/LICENSE.txt). Games in Steam's
// container may not see the system's fonts. The paths are relative to
// linux-layer/, where make runs.

#define SS_FONT(sym, file)                                     \
    asm(".section .rodata\n"                                  \
        ".balign 16\n"                                        \
        ".global " #sym "\n"                                  \
        ".hidden " #sym "\n" #sym ":\n"                       \
        ".incbin \"" file "\"\n"                              \
        ".global " #sym "_end\n"                              \
        ".hidden " #sym "_end\n" #sym "_end:\n"               \
        ".previous\n");

SS_FONT(ss_inter_regular, "third_party/inter/Inter-Regular.ttf")
SS_FONT(ss_inter_semibold, "third_party/inter/Inter-SemiBold.ttf")
SS_FONT(ss_inter_bold, "third_party/inter/Inter-Bold.ttf")
