import { ref, watch } from "vue";

/**
 * How this browser draws the interface, apart from light and dark
 * (theme.ts): which palette, which faces, how large the type is. These are
 * a viewer's choices — a phone and a desk differ, and a reading face is a
 * taste — so they stay in this browser rather than with the server's
 * preferences, like the language does.
 *
 * Each becomes a data attribute on <html> that styles.css reads. The default
 * faces are bundled at startup; another is fetched the first time it is
 * chosen, and the page falls back gracefully until it arrives.
 */
export type Palette = "dock" | "slate" | "ember";
export type InterfaceFont = "instrument-sans" | "inter" | "geist" | "dm-sans" | "system";
export type ChatFont = "interface" | "lora" | "serif";
export type TextScale = "small" | "default" | "large" | "larger" | "largest";

export const PALETTES: readonly Palette[] = ["dock", "slate", "ember"];
export const INTERFACE_FONTS: readonly InterfaceFont[] = ["instrument-sans", "inter", "geist", "dm-sans", "system"];
export const CHAT_FONTS: readonly ChatFont[] = ["interface", "lora", "serif"];
export const TEXT_SCALES: readonly TextScale[] = ["small", "default", "large", "larger", "largest"];
const SCALE_VALUES: Record<TextScale, number> = { small: 0.92, default: 1, large: 1.08, larger: 1.16, largest: 1.28 };

const KEYS = {
  palette: "tendly.palette",
  font: "tendly.font",
  chatFont: "tendly.chat-font",
  textScale: "tendly.text-scale",
} as const;

function read<T extends string>(key: string, allowed: readonly T[], fallback: T): T {
  try {
    const value = localStorage.getItem(key);
    return allowed.includes(value as T) ? (value as T) : fallback;
  } catch {
    return fallback;
  }
}
function write(key: string, value: string, fallback: string) {
  try {
    if (value === fallback) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    /* Private browsing: the choice lasts for this page. */
  }
}

export const palette = ref<Palette>(read(KEYS.palette, PALETTES, "dock"));
export const interfaceFont = ref<InterfaceFont>(read(KEYS.font, INTERFACE_FONTS, "instrument-sans"));
export const chatFont = ref<ChatFont>(read(KEYS.chatFont, CHAT_FONTS, "interface"));
export const textScale = ref<TextScale>(read(KEYS.textScale, TEXT_SCALES, "default"));

/** Faces fetched on demand; the default pair is imported by main.ts. */
const loaders: Partial<Record<InterfaceFont | ChatFont, () => Promise<unknown>>> = {
  inter: () => import("@fontsource-variable/inter"),
  geist: () => import("@fontsource-variable/geist"),
  "dm-sans": () => import("@fontsource-variable/dm-sans"),
  lora: () => import("@fontsource-variable/lora"),
};
const loaded = new Set<string>();
function ensureFace(name: string) {
  const load = loaders[name as InterfaceFont | ChatFont];
  if (!load || loaded.has(name)) return;
  loaded.add(name);
  load().catch(() => loaded.delete(name));
}

function apply() {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  const set = (name: string, value: string, fallback: string) => {
    if (value === fallback) delete root.dataset[name];
    else root.dataset[name] = value;
  };
  set("palette", palette.value, "dock");
  set("font", interfaceFont.value, "instrument-sans");
  set("chatFont", chatFont.value, "interface");
  root.style.setProperty("--text-scale", String(SCALE_VALUES[textScale.value]));
  ensureFace(interfaceFont.value);
  ensureFace(chatFont.value);
}
apply();

watch(palette, value => {
  write(KEYS.palette, value, "dock");
  apply();
});
watch(interfaceFont, value => {
  write(KEYS.font, value, "instrument-sans");
  apply();
});
watch(chatFont, value => {
  write(KEYS.chatFont, value, "interface");
  apply();
});
watch(textScale, value => {
  write(KEYS.textScale, value, "default");
  apply();
});

export function setPalette(value: Palette) {
  palette.value = value;
}
export function setInterfaceFont(value: InterfaceFont) {
  interfaceFont.value = value;
}
export function setChatFont(value: ChatFont) {
  chatFont.value = value;
}
export function setTextScale(value: TextScale) {
  textScale.value = value;
}

/**
 * No gesture zooms the page: not a pinch on a trackpad or a touch screen, nor
 * Ctrl with the wheel. A zoomed page fights a layout built to fit the window,
 * and is easily left somewhere it does not come back from. The browser's own
 * keys (Cmd/Ctrl with +, - and 0) are left alone, and Text size in Settings
 * makes the type larger.
 *
 * Chrome and Firefox send a trackpad's pinch as a wheel with Ctrl held, which
 * only a listener that is not passive can refuse. It looks at one flag, and
 * leaves every other wheel to scroll as it would. Safari sends gesture events
 * instead. On a touch screen `touch-action` in the stylesheet declines the
 * pinch and the double tap, and the second finger is refused here for what
 * does not go by it. Over an iframe the events go to its own page, not here.
 */
export function holdPageScale() {
  if (typeof document === "undefined") return;
  const refuse = (event: Event) => {
    if (event.cancelable) event.preventDefault();
  };
  // Seen first: whatever the pointer is over may keep the event to itself.
  const early = { passive: false, capture: true } as const;
  for (const name of ["gesturestart", "gesturechange", "gestureend"]) document.addEventListener(name, refuse, early);
  document.addEventListener("wheel", event => event.ctrlKey && refuse(event), early);
  document.addEventListener("touchmove", event => event.touches.length > 1 && refuse(event), early);
}
