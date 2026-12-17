# SessionScope Vulkan layer (Linux prototype)
#   make            build the layer and sessionscope-frames
#   make install    install for this user (no root): ~/.local/share/sessionscope
#                   and ~/.local/share/vulkan/implicit_layer.d
#   make uninstall  remove both
#   make hdrtest    build/hdrtest, a window in SDR, HDR10 or scRGB for checking the overlay's colours
#
# libstdc++ and libgcc are linked statically: Proton games run inside the Steam
# Linux Runtime container, whose libstdc++ can be older than the host's.

CXX      ?= g++
CXXFLAGS ?= -O2 -g
CXXFLAGS += -std=c++17 -Wall -Wextra -Wno-missing-field-initializers -fPIC -fvisibility=hidden
LDFLAGS  += -static-libstdc++ -static-libgcc

PREFIX   ?= $(HOME)/.local/share/sessionscope
LAYERDIR ?= $(HOME)/.local/share/vulkan/implicit_layer.d

all: build/libSessionScopeLayer.so build/sessionscope-frames

# The overlay's drawing is the Windows DLL's (overlay-hook/src/draw.cpp) with
# Dear ImGui and its Vulkan backend (overlay-hook/third_party/imgui).
HOOK     = ../overlay-hook
IMGUI    = $(HOOK)/third_party/imgui
DEFINES  = -DNDEBUG -DVK_NO_PROTOTYPES -DIMGUI_IMPL_VULKAN_NO_PROTOTYPES -DIMGUI_DISABLE_OBSOLETE_FUNCTIONS \
           -DIMGUI_DISABLE_DEFAULT_SHELL_FUNCTIONS
INCLUDES = -I$(IMGUI) -I$(IMGUI)/backends -I$(HOOK)/src -Ibuild
OWN_SRC  = src/layer.cpp src/render.cpp src/fonts.cpp $(HOOK)/src/draw.cpp
IMGUI_SRC = $(IMGUI)/imgui.cpp $(IMGUI)/imgui_draw.cpp $(IMGUI)/imgui_tables.cpp $(IMGUI)/imgui_widgets.cpp \
            $(IMGUI)/backends/imgui_impl_vulkan.cpp
OWN_OBJ  = $(patsubst %.cpp,build/obj/%.o,$(notdir $(OWN_SRC)))
IMGUI_OBJ = $(patsubst %.cpp,build/obj/%.o,$(notdir $(IMGUI_SRC)))
FONTS    = third_party/inter/Inter-Regular.ttf third_party/inter/Inter-SemiBold.ttf third_party/inter/Inter-Bold.ttf
HEADERS  = src/render.h src/log.h src/shm.h $(HOOK)/src/shared.h $(HOOK)/src/draw.h

vpath %.cpp src $(HOOK)/src $(IMGUI) $(IMGUI)/backends

build/obj/fonts.o: $(FONTS)
# The overlay's fragment shader (SPIR-V as a C array; needs glslang).
build/overlay_frag.h: src/overlay.frag
	@mkdir -p build
	glslangValidator -V --quiet --vn ss_overlay_frag -o $@ $<
build/obj/render.o: build/overlay_frag.h
build/obj/%.o: %.cpp $(HEADERS)
	@mkdir -p build/obj
	$(CXX) $(CXXFLAGS) $(DEFINES) $(INCLUDES) $(if $(filter $@,$(IMGUI_OBJ)),-w) -c -o $@ $<

build/libSessionScopeLayer.so: $(OWN_OBJ) $(IMGUI_OBJ) src/exports.map
	$(CXX) $(CXXFLAGS) -shared -Wl,--no-undefined -Wl,-z,defs -Wl,--exclude-libs,ALL -Wl,--version-script=src/exports.map -Wl,-Bsymbolic -o $@ $(OWN_OBJ) $(IMGUI_OBJ) $(LDFLAGS) -lpthread -lrt

build/sessionscope-frames: src/frames.cpp src/shm.h
	@mkdir -p build
	$(CXX) $(CXXFLAGS) -o $@ src/frames.cpp $(LDFLAGS) -lrt

# $$LIB is left for the dynamic loader: lib64 for 64-bit games, lib for
# 32-bit ones (a 32-bit build can go next to it later).
install: all
	install -Dm755 build/libSessionScopeLayer.so $(PREFIX)/lib64/libSessionScopeLayer.so
	install -Dm755 build/sessionscope-frames $(PREFIX)/bin/sessionscope-frames
	@mkdir -p $(LAYERDIR)
	sed 's|@LIBRARY@|$(PREFIX)/$$LIB/libSessionScopeLayer.so|' sessionscope_layer.json.in > $(LAYERDIR)/sessionscope_layer.json
	@echo "Installed. Start a game with SESSIONSCOPE_LAYER=1 (Steam: SESSIONSCOPE_LAYER=1 %command%)."

# HDR test window (SDL3 + Vulkan): build/hdrtest sdr|hdr10|scrgb [seconds]
hdrtest: build/hdrtest
build/hdrtest: test/hdrtest.cpp
	@mkdir -p build
	$(CXX) -std=c++17 -O2 -g -Wall -o $@ $< $$(pkg-config --cflags --libs sdl3) -lvulkan

uninstall:
	rm -f $(LAYERDIR)/sessionscope_layer.json
	rm -rf $(PREFIX)/lib64 $(PREFIX)/bin

clean:
	rm -rf build

.PHONY: all install uninstall clean
