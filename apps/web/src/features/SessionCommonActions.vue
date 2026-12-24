<script setup lang="ts">
/**
 * The session's shared actions (session-menu.ts) inside its own "⋯", which
 * holds more than a list. `end` is what comes last there: deleting it.
 */
import { computed, inject } from "vue";
import type { Session } from "@tendly/protocol";
import { useI18n } from "../i18n";
import MenuItems from "./MenuItems.vue";
import { IS_REMOTE_PANE } from "./remote-session";
import { SESSION_ACTIONS } from "./session-actions-context";
import { sessionMenuDelete, sessionMenuMain, type SessionMenuActions } from "./session-menu";

const props = defineProps<{ session: Session; end?: boolean; closeMenu?: () => void }>();
const emit = defineEmits<{ rename: []; environment: []; keep: []; info: [] }>();
const { t } = useI18n();
const remotePane = inject(IS_REMOTE_PANE, false);
const app = inject(SESSION_ACTIONS, null);
const items = computed(() => {
  // A session of another machine is changed there.
  const own = !remotePane && app?.session(props.session.id) ? app : undefined;
  const actions: SessionMenuActions = {
    info: () => emit("info"),
    ...(!remotePane && {
      rename: () => emit("rename"),
      environment: () => emit("environment"),
      keep: () => emit("keep"),
    }),
    ...(own && {
      archive: (archived: boolean) => own.archive(props.session, archived),
      remove: () => own.delete(props.session),
      keepBusy: own.keepBusy(props.session.id),
      ...own.state?.(props.session.id),
    }),
  };
  return props.end ? [sessionMenuDelete(props.session, actions, t)] : sessionMenuMain(props.session, actions, t);
});
</script>

<template>
  <MenuItems :items="items" @close="closeMenu?.()" />
</template>
