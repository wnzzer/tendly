import { onBeforeUnmount, onMounted, onUnmounted, shallowRef, type Ref } from "vue";
import { returnFocusToOpener, surroundings } from "./dialog-focus";

/**
 * The open modal dialogs, the topmost last. Everything outside a modal
 * `<dialog>` is painted beneath it and inert, whatever its z-index, so what has
 * to stay usable over one (the toasts) moves into it.
 */
export const modalDialogs = shallowRef<readonly HTMLDialogElement[]>([]);

/** Show a component's dialog as a modal once mounted, and keep it listed while it is open.
 * Taken off the page without `close()`, the browser does not give the focus back: this does. */
export function useModalDialog(dialog: Ref<HTMLDialogElement | undefined>) {
  let shown: HTMLDialogElement | undefined, opener: HTMLElement | null, around: HTMLElement[];
  const closed = () => {
    modalDialogs.value = modalDialogs.value.filter(item => item !== shown);
  };
  onMounted(() => {
    shown = dialog.value;
    if (!shown) return;
    opener = document.activeElement as HTMLElement | null;
    around = surroundings(opener);
    shown.showModal();
    // A browser may close it past a cancelled Escape, without unmounting it.
    shown.addEventListener("close", closed);
    modalDialogs.value = [...modalDialogs.value, shown];
  });
  onBeforeUnmount(() => {
    shown?.removeEventListener("close", closed);
    closed();
  });
  onUnmounted(() => returnFocusToOpener(opener, around));
}
