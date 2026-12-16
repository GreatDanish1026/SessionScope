# SessionScope Vulkan layer (Linux prototype)
#   make            build the layer and sessionscope-frames
#   make install    install for this user (no root): ~/.local/share/sessionscope
#                   and ~/.local/share/vulkan/implicit_layer.d
#   make uninstall  remove both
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

LAYER_SRC = src/layer.cpp src/render.cpp

build/libSessionScopeLayer.so: $(LAYER_SRC) src/render.h src/log.h src/shm.h src/exports.map ../overlay-hook/src/shared.h
	@mkdir -p build
	$(CXX) $(CXXFLAGS) -shared -Wl,--no-undefined -Wl,-z,defs -Wl,--exclude-libs,ALL -Wl,--version-script=src/exports.map -Wl,-Bsymbolic -o $@ $(LAYER_SRC) $(LDFLAGS) -lpthread -lrt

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

uninstall:
	rm -f $(LAYERDIR)/sessionscope_layer.json
	rm -rf $(PREFIX)/lib64 $(PREFIX)/bin

clean:
	rm -rf build

.PHONY: all install uninstall clean
