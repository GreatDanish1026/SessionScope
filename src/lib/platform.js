// The OS the app runs on, for wording and for features one OS doesn't have.
// WebKitGTK (Linux) says "Linux" in its user agent; WebView2 (Windows) doesn't.
export const isLinux = typeof navigator !== "undefined" && /Linux/.test(navigator.userAgent);
