<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import { errorMessage, providerLabel, request } from "./api";
import ChatEffortChip from "./ChatEffortChip.vue";
import ChatModelChip from "./ChatModelChip.vue";
import type { NativeModel } from "./chat-model";
import { copyText } from "./clipboard";
import Icon from "./Icon.vue";
import { REPORT_STATE_LABEL } from "./orchestrator-chat";
import {
  acceptanceSummary,
  since,
  ticketAttention,
  ticketStatus,
  type Ticket,
  type TicketConfiguration,
} from "./orchestrator";
import { ticketExecutor } from "./ticket-executor";

const props = defineProps<{
  ticket: Ticket;
  profiles: readonly EndpointProfile[];
  destinations: readonly EndpointProfile[];
  restarting: boolean;
  busy: boolean;
  error: string;
  now: number;
  /** Where its worker works: its worktree, else the workspace directory. */
  checkout?: string;
  branch?: string;
}>();
const emit = defineEmits<{ close: []; save: [configuration: TicketConfiguration]; restart: []; openWorker: [] }>();
const { t } = useI18n();
const dialog = ref<HTMLDialogElement>();
const modelChip = ref<InstanceType<typeof ChatModelChip>>();
const editable = computed(() => props.ticket.stage === "draft" || props.ticket.stage === "queued");
const configuring = computed(() => editable.value || props.restarting);
const endpoint = ref(
  props.destinations.some(profile => profile.id === props.ticket.endpoint_id) ? (props.ticket.endpoint_id ?? "") : "",
);
const model = ref(endpoint.value ? (props.ticket.model ?? "") : "");
const effort = ref(endpoint.value ? (props.ticket.effort ?? "") : "");
const profile = computed(() => props.destinations.find(profile => profile.id === endpoint.value));
const selected = computed(() => props.profiles.find(profile => profile.id === props.ticket.endpoint_id));
const options = ref<{
  models: NativeModel[];
  default_model?: string | null;
  efforts: string[];
  catalog_error?: string;
}>();
const catalogError = ref("");
const loading = ref(false);
const defaultModel = computed(() => options.value?.default_model || profile.value?.model || undefined);
const models = computed(() => [
  {
    id: "",
    name: defaultModel.value ? `${t("Endpoint model")} · ${defaultModel.value}` : t("Endpoint model"),
    isDefault: true,
  },
  ...(options.value?.models ?? []),
]);
const efforts = computed(
  () =>
    options.value?.models.find(entry => entry.id === (model.value || defaultModel.value))?.efforts ??
    options.value?.efforts ??
    [],
);
const staleModel = computed(() => !!model.value && !models.value.some(entry => entry.id === model.value));
watch(
  () => profile.value?.id,
  async (id, previous, clean) => {
    let active = true;
    clean(() => {
      active = false;
    });
    options.value = undefined;
    catalogError.value = "";
    loading.value = !!id;
    if (previous) {
      model.value = "";
      effort.value = "";
    }
    if (!id) return;
    try {
      const result = await request<NonNullable<typeof options.value>>(`/endpoint-profiles/${id}/ticket-options`);
      if (active) options.value = result;
    } catch (error) {
      if (active) catalogError.value = errorMessage(error);
    } finally {
      if (active) loading.value = false;
    }
  },
  { immediate: true },
);

function pickModel(id: string) {
  if (model.value !== id) effort.value = "";
  model.value = id;
  modelChip.value?.close(true);
}

function save() {
  if (!profile.value || loading.value || staleModel.value || props.busy) return;
  emit("save", {
    provider: profile.value.provider,
    endpointId: profile.value.id,
    model: model.value,
    effort: effort.value,
  });
}

// What the sections show: all of it read from the ticket, none of it editable here.
const status = computed(() => ticketStatus(props.ticket));
const executor = computed(() => ticketExecutor(props.ticket, props.profiles, t));
const conditions = computed(() => acceptanceSummary(props.ticket.acceptance));
/** Why it is held up or what it asks, once each: the report it handed over is shown further down. */
const notes = computed(() => {
  const ticket = props.ticket;
  const need = ticketAttention(ticket);
  const reserve = ticket.quota_reserve;
  return [
    ...new Set(
      [
        ticket.start_error,
        need && need.kind !== "ready" && !(need.kind === "approval" && ticket.approvals?.length)
          ? need.text === ticket.watchdog_warning
            ? t(need.text)
            : need.text
          : "",
        selected.value?.usable === false ? selected.value.reason_text : "",
        reserve?.message || (reserve?.unknown ? t("Quota unknown") : ""),
        ticket.effort_ignored ? t("The worker ignored the requested thinking depth.") : "",
      ].filter((note): note is string => !!note),
    ),
  ];
});
const configuration = computed(() => {
  const ticket = props.ticket;
  const who = executor.value;
  return [
    ...(configuring.value
      ? []
      : [
          [t("Client"), who.client],
          [t("Endpoint profile"), who.endpoint],
          [t("Model"), who.model],
          [t("Thinking depth"), who.effort],
        ]),
    [t("Base branch"), ticket.base ?? ""],
    [t("Push targets"), ticket.push_to?.join(", ") ?? ""],
    [t("Depends on"), ticket.depends_on_keys.join(", ")],
    [t("Worktree"), t(ticket.isolated ? "Own" : "Shared")],
    [
      t("Worker permissions"),
      ticket.permission_mode === "full_trust" ? t("Full trust") : (ticket.permission_mode ?? ""),
    ],
  ].filter(([, value]) => value);
});
const report = computed(() => props.ticket.last_report ?? props.ticket.delivery_report ?? undefined);
/** A long path keeps its end: the start gives way first. */
const PATH_TAIL = 22;
const path = computed(() => {
  const full = props.checkout ?? "";
  return full.length > PATH_TAIL * 2
    ? { head: full.slice(0, -PATH_TAIL), tail: full.slice(-PATH_TAIL) }
    : { head: full, tail: "" };
});
const copied = ref(false);
async function copyPath() {
  if (!props.checkout) return;
  try {
    await copyText(props.checkout);
    copied.value = true;
    setTimeout(() => (copied.value = false), 1500);
  } catch {
    /* The path stays selectable. */
  }
}

onMounted(() => dialog.value?.showModal());
</script>

<template>
  <dialog ref="dialog" class="ticket-details" :aria-label="t('Ticket details')" @cancel.prevent="emit('close')">
    <header class="td-head">
      <h2>
        <span class="td-key">{{ ticket.key }}</span>{{ ticket.title }}
      </h2>
      <button type="button" class="icon-button td-close" :aria-label="t('Close')" @click="emit('close')">
        <Icon name="close" :size="14" />
      </button>
    </header>
    <div class="td-body">
      <!-- Where it stands and the one thing to do about it. -->
      <section class="td-sec td-status">
        <div class="td-state">
          <span :class="['td-dot', status.tone]" />
          <b :class="['td-st', status.tone]">{{ t(status.label) }}</b>
          <span v-if="ticket.last_progress_at" class="td-ago">
            {{
              t("Last progress {n} min ago", {
                n: String(Math.max(0, Math.floor((now - Date.parse(ticket.last_progress_at)) / 60000))),
              })
            }}
          </span>
          <span v-else class="td-ago">{{ since(ticket.last_report?.created_at ?? ticket.updated_at, now) }}</span>
        </div>
        <p v-for="note in notes" :key="note" class="td-note">{{ note }}</p>
        <slot name="permissions" />
        <div v-if="!configuring" class="td-actions">
          <slot name="actions" />
          <button v-if="ticket.stage === 'running'" type="button" class="small-button" @click="emit('restart')">
            {{ t("Continue on another endpoint") }}
          </button>
        </div>
        <p v-if="error" class="inline-error" role="alert">{{ error }}</p>
      </section>

      <section v-if="ticket.acceptance.length" class="td-sec">
        <h3>
          {{ t("Acceptance conditions") }}<span>{{ conditions.met }}/{{ conditions.total }}</span>
        </h3>
        <p v-if="ticket.reviewer" class="td-note">
          {{ t("Reviewer") }} · {{ providerLabel(ticket.reviewer.provider) }}
          <template v-if="ticket.reviewer.endpoint"> · {{ ticket.reviewer.endpoint }}</template>
          · {{ ticket.reviewer.model ?? t("Client default") }}
        </p>
        <div class="td-conditions"><slot name="acceptance" /></div>
      </section>

      <section class="td-sec">
        <h3>{{ t("Run configuration") }}</h3>
        <form v-if="configuring" @submit.prevent="save">
          <label>
            {{ t("Endpoint profile") }}
            <select v-model="endpoint" :disabled="busy">
              <option value="" disabled>{{ t("Choose an endpoint") }}</option>
              <option v-for="destination in destinations" :key="destination.id" :value="destination.id">
                {{ providerLabel(destination.provider) }} · {{ destination.name }}
              </option>
            </select>
          </label>
          <div v-if="profile" class="configuration">
            <ChatModelChip
              ref="modelChip"
              :session="profile"
              :models="models"
              :current="model"
              :endpoint-name="profile.name"
              :endpoint-catalog="options?.models ?? []"
              :from-endpoint="!!options"
              :pickable="!loading && !busy"
              tunable
              openable
              listed-only
              @pick="pickModel"
            />
            <ChatEffortChip
              v-if="efforts.length"
              inline-panel
              :choices="efforts"
              :live="effort"
              :manual="!profile.native_config"
              :configurable="!busy"
              :adjustable="!busy"
              @pick="effort = $event"
            />
          </div>
          <p v-if="profile && options && !efforts.length" class="td-note">
            {{ t("Thinking depth is unavailable for this model.") }}
          </p>
          <p v-if="staleModel && !loading" class="td-note">{{ t("Choose an available model.") }}</p>
          <p v-if="catalogError || (options?.catalog_error && !options.models.length)" class="td-note">
            {{ catalogError || options?.catalog_error }}
          </p>
          <button type="submit" class="small-button primary" :disabled="!profile || loading || staleModel || busy">
            {{ t(restarting ? "Continue on another endpoint" : "Save") }}
          </button>
        </form>
        <dl v-if="configuration.length" class="td-kv">
          <template v-for="[label, value] in configuration" :key="label">
            <dt>{{ label }}</dt>
            <dd>{{ value }}</dd>
          </template>
        </dl>
      </section>

      <section v-if="report" class="td-sec">
        <h3>
          {{ t("Latest report")
          }}<span
            >{{ REPORT_STATE_LABEL[report.state] ? t(REPORT_STATE_LABEL[report.state]) : report.state }} ·
            {{ since(report.created_at, now) }}</span
          >
        </h3>
        <p class="td-text">{{ report.summary }}</p>
        <p v-if="report.question" class="td-text">{{ report.question }}</p>
        <details v-if="report.detail" class="td-fold">
          <summary>{{ t("Details") }}</summary>
          <pre>{{ report.detail }}</pre>
        </details>
      </section>

      <section class="td-sec">
        <details class="td-fold td-task">
          <summary>{{ t("Original task") }}</summary>
          <pre>{{ ticket.task }}</pre>
        </details>
      </section>

      <section v-if="checkout || branch || ticket.session_id" class="td-sec">
        <h3>{{ t("Work location") }}</h3>
        <dl class="td-kv">
          <template v-if="checkout">
            <dt>{{ t("Working directory") }}</dt>
            <dd class="td-path" :title="checkout">
              <span class="td-path-head">{{ path.head }}</span><span v-if="path.tail" class="td-path-tail">{{
                path.tail
              }}</span>
              <button type="button" class="td-copy" :aria-label="t('Copy path')" @click="copyPath">
                {{ copied ? t("Copied") : t("Copy") }}
              </button>
            </dd>
          </template>
          <template v-if="branch">
            <dt>{{ t("Branch") }}</dt>
            <dd class="td-mono">{{ branch }}</dd>
          </template>
          <template v-if="ticket.session_id">
            <dt>{{ t("Worker session") }}</dt>
            <dd>
              <button type="button" class="td-link" @click="emit('openWorker')">{{ t("Open") }}</button>
            </dd>
          </template>
        </dl>
      </section>
    </div>
  </dialog>
</template>

<style scoped>
.ticket-details {
  width: min(520px, calc(100vw - 24px));
  max-height: calc(100dvh - 24px);
  padding: 0;
  border: 1px solid var(--line);
  border-radius: var(--radius-lg);
  background: var(--surface);
  color: var(--ink);
  font-size: var(--text-sm);
  container-type: inline-size;
}
.ticket-details[open] {
  display: flex;
  flex-direction: column;
}
.ticket-details::backdrop {
  background: rgb(0 0 0 / 40%);
}
.td-head {
  display: flex;
  flex: none;
  align-items: flex-start;
  gap: var(--space-2);
  padding: var(--space-4) var(--space-4) var(--space-3) var(--space-5);
  border-bottom: 1px solid var(--line);
}
h2 {
  flex: 1;
  min-width: 0;
  margin: 0;
  font-size: var(--text-base);
  line-height: 1.45;
  overflow-wrap: anywhere;
}
.td-key {
  margin-right: var(--space-2);
  color: var(--muted);
  font-weight: 400;
  font-variant-numeric: tabular-nums;
}
.td-close {
  flex: none;
}
.td-body {
  flex: 1;
  min-height: 0;
  overflow: hidden auto;
  padding: 0 var(--space-5) var(--space-2);
}
/* Every section is the same block: a small title, then its content. */
.td-sec {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-2);
  padding: var(--space-3) 0;
}
.td-sec + .td-sec {
  border-top: 1px solid var(--line);
}
h3,
.td-fold > summary {
  margin: 0;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 600;
}
h3 {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--space-2);
}
h3 span,
.td-ago {
  color: var(--faint);
  font-weight: 400;
  font-variant-numeric: tabular-nums;
}
.td-state {
  display: flex;
  align-items: center;
  gap: var(--space-2);
}
.td-ago {
  margin-left: auto;
  font-size: var(--text-xs);
}
.td-dot {
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--faint);
}
.td-dot.ok {
  background: var(--ok);
}
.td-dot.run {
  background: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.td-dot.wait {
  background: var(--warn);
}
.td-dot.ask {
  background: var(--info);
}
.td-dot.danger {
  background: var(--danger);
}
.td-st {
  color: var(--ink-soft);
  font-weight: 600;
}
.td-st.wait {
  color: var(--warn-ink);
}
.td-st.ask {
  color: var(--info-ink);
}
.td-st.run {
  color: var(--accent-ink);
}
.td-st.ok {
  color: var(--ok-ink);
}
.td-st.danger {
  color: var(--danger-ink);
}
.td-note,
.td-text {
  margin: 0;
  line-height: 1.55;
  overflow-wrap: anywhere;
}
.td-note {
  color: var(--ink-soft);
}
.td-text {
  white-space: pre-wrap;
}
.td-actions,
.configuration {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  flex-wrap: wrap;
}
.td-actions:empty {
  display: none;
}
.td-conditions {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-2);
  font-size: var(--text-sm);
}
/* Key and value in two columns, the same grid wherever one is listed. */
.td-kv {
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  gap: var(--space-1) var(--space-4);
  margin: 0;
}
.td-kv dt {
  color: var(--muted);
}
.td-kv dd {
  min-width: 0;
  margin: 0;
  overflow-wrap: anywhere;
}
.td-mono,
.td-path {
  font-family: var(--mono);
  font-size: var(--text-xs);
  line-height: 1.6;
}
.td-path {
  display: flex;
  align-items: baseline;
  white-space: nowrap;
}
.td-path-head {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.td-path-tail {
  flex: none;
}
.td-copy,
.td-link {
  flex: none;
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--accent-ink);
  font: inherit;
  font-family: var(--font-ui, inherit);
  cursor: pointer;
}
.td-copy {
  margin-left: var(--space-2);
  font-size: var(--text-xs);
}
.td-copy:hover,
.td-link:hover {
  text-decoration: underline;
}
/* Long text stays folded; opened, it scrolls inside its own box. */
.td-fold > summary {
  cursor: pointer;
  user-select: none;
}
.td-fold pre {
  max-height: 240px;
  margin: var(--space-2) 0 0;
  padding: var(--space-2) var(--space-3);
  overflow: auto;
  border-radius: var(--radius-sm);
  background: var(--fill);
  color: var(--ink-soft);
  font-family: var(--mono);
  font-size: var(--text-xs);
  line-height: 1.6;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
form,
label {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-2);
}
label {
  color: var(--muted);
}
select {
  min-width: 0;
  width: 100%;
  min-height: 36px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background-color: var(--surface);
  color: var(--ink);
  padding: 6px 10px;
}
.configuration {
  align-items: flex-start;
}
.configuration > :deep(.chip-menu) {
  max-width: 100%;
}
.configuration > :deep(.chip-menu[open]) {
  flex-basis: 100%;
}
.configuration > :deep(.chip-menu[open] .chip-menu-panel) {
  width: 100%;
  max-width: 100%;
}
.configuration > :deep(.chat-effort-body) {
  width: auto;
  max-width: none;
}
form > button {
  justify-self: start;
}
</style>
