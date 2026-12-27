<script setup lang="ts">
/**
 * What the person decides about a ticket whose worker on another machine does
 * not simply go on: let it go on, send a message again that may be lost, send
 * the ticket out anew (there, elsewhere or here), or drop it. Nothing of it
 * happens by itself. Sending out anew first says what stays behind.
 */
import { computed, nextTick, onBeforeUnmount, ref } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import ActionButton from "./ActionButton.vue";
import { errorMessage, providerLabel } from "./api";
import { machineProblem } from "./machine-problem";
import MachineProblem from "./MachineProblem.vue";
import type { PendingKind } from "./ledger-actions";
import type { Ticket, TicketConfiguration } from "./orchestrator";
import { peerEndpoints, readPeers, ticketsLine, type Peer, type PeerEndpoint } from "./peers";
import { leftThere, machineName, remoteChoices } from "./ticket-remote";
import { useI18n } from "../i18n";

const props = defineProps<{
  ticket: Ticket;
  /** The endpoints of this machine a ticket can go to now. */
  destinations: readonly EndpointProfile[];
  /** Something about the ticket is on its way. */
  busy: boolean;
  /** Which, while something turns for it. */
  doing?: PendingKind;
}>();
const emit = defineEmits<{
  continue: [resend?: string];
  /** An empty machine is this one. */
  restart: [configuration: TicketConfiguration, machine: string];
  cancel: [];
}>();
const { t } = useI18n();
const choices = computed(() => remoteChoices(props.ticket));
const machine = computed(() => machineName(props.ticket, t));

/** The message last asked to be sent again; empty for going on. */
const asked = ref("");
function goOn(resend = "") {
  asked.value = resend;
  emit("continue", resend || undefined);
}

const HERE = "";
const opened = ref(false);
const first = ref<HTMLSelectElement>();
const peers = ref<Peer[]>([]);
const peersProblem = ref("");
const looking = ref(false);
const target = ref(HERE);
const endpoint = ref("");
const listed = ref<PeerEndpoint[]>([]);
const listing = ref(false);
/** Why the machine chosen takes no ticket, and why its endpoints are not known. */
const refusal = ref("");
const unlisted = ref("");
let asking = 0;
onBeforeUnmount(() => asking++);

/** The endpoint the ticket has is good for its own machine only. */
const own = computed(() => !!props.ticket.machine && target.value === props.ticket.machine);
const machines = computed(() =>
  peers.value
    .filter(peer => peer.granted !== undefined && (peer.online !== null || peer.id === props.ticket.machine))
    .map(peer => {
      const why =
        peer.online === false || peer.online === null
          ? // It can wait there for its own machine; of another nothing can be chosen.
            peer.id === props.ticket.machine && props.ticket.endpoint_id
            ? ""
            : t("out of reach")
          : peer.tickets_problem
            ? t("takes no tickets")
            : "";
      return { peer, why };
    }),
);
const chosen = computed(() => peers.value.find(peer => peer.id === target.value));
const endpoints = computed<PeerEndpoint[]>(() => {
  if (target.value === HERE)
    return props.destinations.map(profile => ({
      id: profile.id,
      name: profile.name,
      provider: profile.provider,
      model: profile.model,
      usable: true,
    }));
  if (own.value && props.ticket.endpoint_id && !listed.value.some(item => item.id === props.ticket.endpoint_id))
    return listing.value || !unlisted.value
      ? listed.value
      : [
          {
            id: props.ticket.endpoint_id,
            name: props.ticket.remote?.endpoint?.name || t("The endpoint it had"),
            provider: props.ticket.provider,
            usable: true,
          },
        ];
  return listed.value;
});
const picked = computed(() => endpoints.value.find(item => item.id === endpoint.value && item.usable));
const left = computed(() => leftThere(props.ticket, t));

/** The ticket's own if it is there, else one of the same client, else the first that can run. */
function pick() {
  const usable = endpoints.value.filter(item => item.usable);
  const same = own.value ? usable.find(item => item.id === props.ticket.endpoint_id) : undefined;
  endpoint.value = (same ?? usable.find(item => item.provider === props.ticket.provider) ?? usable[0])?.id ?? "";
}
async function choose(id: string) {
  target.value = id;
  const turn = ++asking;
  listed.value = [];
  refusal.value = unlisted.value = "";
  listing.value = false;
  if (id !== HERE) {
    listing.value = true;
    endpoint.value = "";
    try {
      const answer = await peerEndpoints(id);
      if (turn !== asking) return;
      listed.value = answer.endpoints;
      unlisted.value = answer.problem ?? "";
    } catch (cause) {
      if (turn !== asking) return;
      refusal.value = errorMessage(cause);
    }
    listing.value = false;
  }
  pick();
}
async function open() {
  opened.value = true;
  looking.value = true;
  peersProblem.value = "";
  void choose(HERE);
  void nextTick(() => first.value?.focus());
  const turn = asking;
  try {
    peers.value = (await readPeers()).peers;
  } catch (cause) {
    peersProblem.value = errorMessage(cause);
  }
  looking.value = false;
  // Where it was, if that still takes it. What was picked meanwhile stands.
  const back = machines.value.find(item => item.peer.id === props.ticket.machine);
  if (opened.value && turn === asking && back && !back.why && back.peer.online) await choose(back.peer.id);
}
function send() {
  const to = picked.value;
  if (!to || props.busy || looking.value || listing.value) return;
  // The same endpoint keeps the ticket's model and depth; another starts on its own.
  const same = own.value && to.id === props.ticket.endpoint_id;
  emit(
    "restart",
    {
      provider: to.provider,
      endpointId: to.id,
      model: same ? (props.ticket.model ?? "") : "",
      effort: same ? (props.ticket.effort ?? "") : "",
      ...(same ? { codex_fast: !!props.ticket.codex_fast } : {}),
    },
    target.value,
  );
}
</script>

<template>
  <div v-if="choices" class="there-do" data-remote-actions>
    <ul v-if="choices.resend.length" class="there-lost">
      <li v-for="message in choices.resend" :key="message.message_id">
        <div>
          <p>{{ t("Not known whether this arrived:") }}</p>
          <blockquote>{{ message.text || t("(its text is not here)") }}</blockquote>
          <MachineProblem v-if="message.error" :problem="message.error" />
        </div>
        <ActionButton
          class="small-button"
          :busy="doing === 'continue' && asked === message.message_id"
          :busy-label="t('Sending…')"
          :disabled="busy"
          @click="goOn(message.message_id)"
          >{{ t("Send this message again") }}</ActionButton
        >
      </li>
    </ul>
    <div v-if="!opened" class="there-buttons">
      <ActionButton
        v-if="choices.goOn"
        class="small-button primary"
        :busy="doing === 'continue' && !asked"
        :busy-label="t('Continuing…')"
        :disabled="busy"
        @click="goOn()"
        >{{ t("Continue") }}</ActionButton
      >
      <button v-if="choices.restart" type="button" class="small-button" :disabled="busy" @click="open">
        {{ t("Send out anew…") }}
      </button>
      <button v-if="choices.cancel" type="button" class="small-button" :disabled="busy" @click="emit('cancel')">
        {{ t("Cancel ticket") }}
      </button>
    </div>
    <form v-else class="there-anew" :aria-label="t('Send out anew')" @submit.prevent="send">
      <label>
        <span>{{ t("Machine") }}</span>
        <select
          ref="first"
          :value="target"
          :disabled="busy"
          data-anew-machine
          @change="choose(($event.target as HTMLSelectElement).value)"
        >
          <option :value="HERE">{{ t("This machine") }}</option>
          <option v-for="{ peer, why } in machines" :key="peer.id" :value="peer.id" :disabled="!!why">
            {{ peer.name }}{{ why ? ` · ${why}` : "" }}
          </option>
        </select>
      </label>
      <label>
        <span>{{ t("Endpoint") }}</span>
        <select v-model="endpoint" :disabled="busy || listing || !endpoints.length" data-anew-endpoint>
          <option v-if="!endpoints.length" value="">
            {{ listing ? t("Checking…") : t("No endpoint can run it there") }}
          </option>
          <option v-for="item in endpoints" :key="item.id" :value="item.id" :disabled="!item.usable">
            {{ providerLabel(item.provider) }} · {{ item.name }}{{ item.model ? ` · ${item.model}` : ""
            }}{{ item.usable ? "" : ` · ${t("cannot run now")}` }}
          </option>
        </select>
      </label>
      <p v-if="looking" class="there-soft" role="status">{{ t("Looking at the other machines…") }}</p>
      <p v-if="peersProblem" class="inline-error">{{ peersProblem }}</p>
      <p v-if="refusal" class="inline-error" role="alert">
        {{ chosen && ticketsLine(chosen, t)?.ok === false ? ticketsLine(chosen, t)!.text : refusal }}
      </p>
      <p v-else-if="unlisted" class="there-soft">
        {{
          t("It cannot be asked now: {why} The ticket waits until it can.", { why: machineProblem(unlisted, t).text })
        }}
      </p>
      <div class="there-left" data-left-there>
        <strong>{{ t("What stays on {machine}", { machine }) }}</strong>
        <ul>
          <li v-for="line in left" :key="line">{{ line }}</li>
        </ul>
      </div>
      <div class="there-buttons end">
        <button type="button" class="small-button" :disabled="busy" @click="opened = false">{{ t("Back") }}</button>
        <ActionButton
          class="small-button primary"
          :busy="doing === 'restart'"
          :busy-label="t('Sending out anew…')"
          :disabled="busy || looking || listing || !picked"
          @click="send"
          >{{ t("Confirm and send out anew") }}</ActionButton
        >
      </div>
    </form>
  </div>
</template>

<style scoped>
.there-do,
.there-anew {
  display: grid;
  gap: var(--space-3);
  min-width: 0;
}
.there-anew {
  padding: var(--space-3);
  border: 1px solid var(--line-strong);
  border-radius: var(--radius-sm);
}
.there-buttons {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
}
.there-buttons.end {
  justify-content: flex-end;
}
.there-do .small-button:not(.primary) {
  border: 1px solid var(--line-strong);
}
.there-lost {
  display: grid;
  gap: var(--space-2);
  margin: 0;
  padding: 0;
  list-style: none;
}
.there-lost > li {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2) var(--space-3);
  padding: var(--space-3);
  border: 1px solid var(--warn-line);
  border-radius: var(--radius-sm);
}
.there-lost > li > div {
  flex: 1 1 220px;
  min-width: 0;
  color: var(--muted);
}
.there-lost p,
.there-lost blockquote {
  margin: 0;
  overflow-wrap: anywhere;
}
.there-lost p {
  font-size: var(--text-xs);
}
.there-lost blockquote {
  display: -webkit-box;
  overflow: hidden;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 3;
  color: var(--ink);
}
.there-anew label {
  display: grid;
  grid-template-columns: 4.5em minmax(0, 1fr);
  align-items: center;
  gap: var(--space-2);
}
.there-anew label > span {
  color: var(--muted);
}
.there-anew select {
  width: 100%;
  min-width: 0;
  min-height: 28px;
  padding: 0 var(--space-2);
  border: 1px solid var(--line-strong);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--ink);
  font: inherit;
  font-size: var(--text-sm);
}
.there-anew p {
  margin: 0;
}
.there-soft {
  color: var(--muted);
  font-size: var(--text-xs);
}
.there-left {
  padding: var(--space-2) var(--space-3);
  border-radius: var(--radius-sm);
  background: var(--sunken);
  font-size: var(--text-xs);
  line-height: 1.6;
}
.there-left ul {
  margin: 2px 0 0;
  padding-left: 1.3em;
}
.there-left li {
  overflow-wrap: anywhere;
}
@media (pointer: coarse) {
  .there-anew select {
    min-height: 36px;
    font-size: var(--input-text);
  }
}
</style>
