/** True for a key press that belongs to an input method still composing, so
 * Enter only picks a candidate and Esc only drops it. Safari ends the
 * composition before the keydown, and keyCode 229 is all that is left to tell. */
export function isComposingKey(event: Partial<Pick<KeyboardEvent, "isComposing" | "keyCode">>): boolean {
  return !!event.isComposing || event.keyCode === 229;
}
