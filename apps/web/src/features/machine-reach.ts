import { readonly, ref } from "vue";

const turns = ref(0);
/** Goes up when a tab finds that its machine went out of reach or came back: the list of machines looks again. */
export const machineTurns = readonly(turns);
export const machineTurned = () => {
  turns.value++;
};
