// WKWebView reports MacIntel on Apple Silicon as well as on Intel Macs.
export const macOS = typeof navigator !== 'undefined' && navigator.platform.startsWith('Mac')
export const modifier = macOS ? '⌘' : 'Ctrl'
