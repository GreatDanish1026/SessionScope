/// The delay frame generation adds by holding each game frame back while the
/// generated ones go first: the game's frame time less the on-screen frame
/// time (half a game frame at 2x, 3/4 at 4x). The generation work itself
/// comes on top, so this is the least it adds.
export function fgDelayMs(avgFps, renderedFps) {
  if (!(avgFps > 0) || !(renderedFps > 0) || renderedFps >= avgFps) return null;
  return 1000 / renderedFps - 1000 / avgFps;
}
