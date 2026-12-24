import { onBeforeUnmount, onMounted, shallowRef, type Ref } from "vue";

/**
 * The open modal dialogs, the topmost last. Everything outside a modal
 * `<dialog>` is painted beneath it and inert, whatever its z-index, so what has
 * to stay usable over one (the toasts) moves into it.
 */
export const modalDialogs = shallowRef<readonly HTMLDialogElement[]>([]);

/** Show a component's dialog as a modal once mounted, and keep it listed while it is open. */
export function useModalDialog(dialog: Ref<HTMLDialogElement | undefined>) {
  let shown: HTMLDialogElement | undefined;
  const closed = () => {
    modalDialogs.value = modalDialogs.value.filter(item => item !== shown);
  };
  onMounted(() => {
    shown = dialog.value;
    if (!shown) return;
    shown.showModal();
    // A browser may close it past a cancelled Escape, without unmounting it.
    shown.addEventListener("close", closed);
    modalDialogs.value = [...modalDialogs.value, shown];
  });
  onBeforeUnmount(() => {
    shown?.removeEventListener("close", closed);
    closed();
  });
}
