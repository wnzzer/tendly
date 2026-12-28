<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from "vue";
import Icon from "./Icon.vue";
import { machineTurned } from "./machine-reach";
import MachineProblem from "./MachineProblem.vue";
import Skeleton from "./Skeleton.vue";
import { machineProblem } from "./machine-problem";
import { vLeaving } from "./leaving-rows";
import { showToast } from "./toasts";
import ActionButton from "./ActionButton.vue";
import LeavingRows from "./LeavingRows.vue";
import CopyButton from "./CopyButton.vue";
import { errorMessage, providerLabel } from "./api";
import {
  GRANTS,
  GRANT_LABELS,
  GRANT_NOTES,
  INVITE_LINK_LABELS,
  discoverPeers,
  foundAction,
  inviteLinks,
  invitePeer,
  lacksLan,
  looksLikeAddress,
  looksLikeInvite,
  pairProblem,
  pairReason,
  reachedAt,
  reachesBack,
  requestPairing,
  routeNotes,
  readyToPair,
  splitInvite,
  ticketsLine,
  unusedAddresses,
  openPeer,
  opensWindow,
  peerState,
  peerSessions,
  readPeers,
  regrantPeer,
  REMOTE_STATE_LABELS,
  remoteState,
  removePeer,
  type Discovered,
  type Grant,
  type Invite,
  type Peer,
  type RemoteSession,
  type RemoteSessions,
} from "./peers";
import { readTailnet, switchTailnet, type TailnetStatus } from "./tailnet";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";
import InlineError from "./InlineError.vue";
import { explainError, type Explained } from "./explain-error";

/**
 * Other machines running Tendly, paired with this one.
 *
 * Nothing sits between them: each machine keeps its own sessions and decides
 * what each other machine may do there. This page is where that is decided,
 * and where the other machines' sessions are seen and opened.
 *
 * Adding one happens here in one go: an invite link the other machine made is
 * pasted into the one field, whoever's machine it is. The machines of this
 * Tailscale account are listed too and pair with a click, Remote access
 * turning on first when it is off.
 */
const emit = defineEmits<{
  remote: [];
  /** One of another machine's sessions, in a tab here. */
  openSession: [machine: { id: string; name: string }, session: RemoteSession];
}>();
const { t } = useI18n();

const name = ref(""),
  peers = ref<Peer[]>(),
  error = ref("");
const loading = ref(false);

// What the machine being added may do here, and what this one may do there.
// An invite carries the second already; a machine of the same account takes it.
const here = ref<Grant>("view"),
  there = ref<Grant>("spawn");
// Inviting: this machine makes a link the other one redeems, which keeps the
// grant it was made with.
const invite = ref<Invite & { grant: Grant }>(),
  inviteError = ref(""),
  inviting = ref(false);
/**
 * Adding: the link another machine made. One field takes it, and opens where it
 * stands into the address and the code (`apart`) once it holds either; the
 * field stays the same element, so neither focus nor what is typed is lost.
 */
const link = ref(""),
  code = ref(""),
  addError = ref(""),
  adding = ref(false),
  /** Pair was pressed, and whether that would go one way is not known yet. */
  checkingBack = ref(false);
/** The fields stay as they are while what they say is checked and sent. */
const held = computed(() => adding.value || checkingBack.value);
const apart = ref(false),
  manual = ref(false),
  recognised = ref(false),
  dragging = ref(false),
  added = ref("");
const uid = useId();
const addressField = ref<HTMLInputElement>(),
  codeField = ref<HTMLInputElement>(),
  pairButton = ref<InstanceType<typeof ActionButton>>(),
  guideButton = ref<InstanceType<typeof ActionButton>>(),
  addStatus = ref<HTMLElement>();
const linkOk = computed(() => readyToPair(link.value, code.value));
const problem = computed(() => (addError.value ? pairProblem(addError.value) : undefined));
/** An invite link in either field fills both: the address here, its code there. */
function takeInvite(text: string): boolean {
  const parts = splitInvite(text);
  if (!parts) return false;
  link.value = parts.address;
  code.value = parts.code;
  apart.value = recognised.value = true;
  manual.value = false;
  addError.value = added.value = "";
  return true;
}
/** On to the one thing left to do. Never done for the person: pairing lets the other machine in. */
async function focusPair() {
  await nextTick();
  (guideButton.value ?? pairButton.value)?.focus();
}
/** Pasted or dropped whole, it replaces what the fields held, wherever the caret was. */
function takeTransfer(event: ClipboardEvent | DragEvent) {
  dragging.value = false;
  if (held.value) return event.preventDefault();
  const data = "clipboardData" in event ? event.clipboardData : (event as DragEvent).dataTransfer;
  if (!takeInvite(data?.getData("text") ?? "")) return;
  event.preventDefault();
  void focusPair();
}
/** The fields take a drop by themselves; the rest of the box has to say it does. */
function dragOver(event: DragEvent) {
  dragging.value = true;
  if (!(event.target instanceof HTMLInputElement)) event.preventDefault();
}
function dragLeave(event: DragEvent) {
  if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node | null)) dragging.value = false;
}
function edited() {
  addError.value = added.value = "";
  recognised.value = false;
  if (code.value || looksLikeAddress(link.value)) apart.value = true;
}
/**
 * Typed by hand, it is taken apart only once the field is left: splitting on the
 * way would take the code at its first letter. Switching to another window keeps
 * the field focused, so that is not leaving it.
 */
function leaveField(event: FocusEvent) {
  const field = event.target as HTMLInputElement;
  if (field === document.activeElement || held.value || takeInvite(field.value)) return;
  if (link.value.trim() || code.value.trim()) apart.value = true;
  else if (!manual.value && !(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node | null))
    apart.value = false;
}
function submitField(event: KeyboardEvent) {
  // A key held down is not a second press, which goes on past what the first brought up.
  if (isComposingKey(event) || event.repeat) return;
  takeInvite((event.target as HTMLInputElement).value);
  submit();
}
function submit(event?: MouseEvent) {
  // Nor is the second half of a double click.
  if (!linkOk.value || held.value || checkingTailscale.value || (event && event.detail > 1)) return;
  void (needsTailscale.value ? checkTailscaleAndPair() : checkBackAndPair(oneWay.value));
}
function clearFields() {
  link.value = code.value = addError.value = "";
  apart.value = manual.value = recognised.value = tailnetUnknownHere.value = false;
}
function startOver() {
  if (held.value) return;
  clearFields();
  addressField.value?.focus();
}
function typeByHand() {
  apart.value = manual.value = true;
  added.value = "";
  addressField.value?.focus();
}
/**
 * A link to a tailnet name opens only while Tailscale runs here, on the same
 * tailnet. When it does not, pairing cannot work, and a line of the server's
 * words under the field was all anyone got; a card says what to do, before
 * pressing Pair as well as after.
 */
const linkHost = computed(() => {
  try {
    const typed = link.value.trim();
    return new URL(typed.includes("://") ? typed : `http://${typed}`).hostname.toLowerCase();
  } catch {
    return "";
  }
});
const tailnetLink = computed(() => linkHost.value.endsWith(".ts.net"));
const tailnetUnknownHere = ref(false);
const needsTailscale = computed(() => tailnetLink.value && (!!findError.value || tailnetUnknownHere.value));
const checkingTailscale = ref(false);
// Another machine's name says nothing about whether this one resolves.
watch(linkHost, () => {
  tailnetUnknownHere.value = false;
});
async function checkTailscaleAndPair() {
  checkingTailscale.value = true;
  try {
    await find();
  } finally {
    checkingTailscale.value = false;
  }
  if (!findError.value) {
    tailnetUnknownHere.value = false;
    // Asked before this machine was on the tailnet, and the card had the note's place.
    asked = undefined;
    await checkBackAndPair(false);
    // The button pressed went with its card; the next press is on this one.
    if (oneWay.value && linkOk.value && !addError.value) void focusPair();
  }
}

// The tailnet: how the machines find each other.
const tailnet = ref<TailnetStatus>(),
  turningOn = ref(false);
const live = computed(() => tailnet.value?.phase === "live");
/** Whether pairing with this very address would go one way, as the server says. */
const oneWay = ref(false);
/** What it was asked last, so that pressing Pair waits for that answer and asks no second time. */
let asked: { about: string; answer: Promise<boolean> } | undefined;
/** The same whether a link is still whole or taken apart, as pressing Pair does to one typed. */
const target = computed(() => splitInvite(link.value)?.address ?? link.value.trim());
const askedAbout = () => `${tailnet.value?.phase} ${target.value}`;
function goesOneWay(): Promise<boolean> {
  const about = askedAbout();
  if (asked?.about !== about) {
    const answer = reachesBack(target.value).then(
      ({ back }) => !back,
      // Not known: pairing says what is wrong, and the next press asks again.
      () => {
        if (asked?.about === about) asked = undefined;
        return false;
      },
    );
    asked = { about, answer };
  }
  return asked!.answer;
}
/**
 * Pairing one way is said first: it takes another press, once that has been on
 * the page. `told` is whether it was when Pair was pressed.
 */
async function checkBackAndPair(told: boolean) {
  if (!told) {
    checkingBack.value = true;
    try {
      let about: string;
      do {
        about = askedAbout();
        oneWay.value = await goesOneWay();
      } while (about !== askedAbout());
    } finally {
      checkingBack.value = false;
    }
    if (oneWay.value || disposed) return;
  }
  await pair();
}
watch([linkOk, target, () => tailnet.value?.phase], ([ready], _, onCleanup) => {
  oneWay.value = false;
  if (!ready) return;
  let stale = false;
  const ask = async () => {
    const answer = await goesOneWay();
    if (!stale) oneWay.value = answer;
  };
  const waiting = setTimeout(() => void ask(), recognised.value ? 0 : 300);
  onCleanup(() => {
    stale = true;
    clearTimeout(waiting);
  });
});
/** Only a machine of the same account takes what this one asks for there. */
const asksThere = computed(() => !!found.value?.some(machine => foundAction(machine) === "pair"));
const found = ref<Discovered[]>(),
  finding = ref(false),
  findError = ref<Explained>();
/** This machine's own Tailscale is in the way (peers.rs), rather than Tendly or the connection to it. */
const tailnetUnread = computed(() => !!findError.value?.original.includes("The tailnet could not be read"));
const pairing = ref<string>(),
  pairErrors = ref<Record<string, string>>({});
const open = ref<Record<string, RemoteSessions | "loading" | { error: string }>>({});
const confirmRemove = ref<string>(),
  /** Machines whose grant is being saved: several may be at once. */
  busy = ref(new Set<string>());

let timer: ReturnType<typeof setTimeout> | undefined,
  disposed = false,
  /**
   * Lists asked for, in order; the newest one shown; and the last asked for
   * before something was changed here. One from before either may say what no
   * longer holds, however late it comes.
   */
  asks = 0,
  shown = 0,
  outdated = 0;
/** Something is being changed, or was: the lists on their way do not have it. */
const changed = () => {
  outdated = asks;
};
async function load(quiet = false): Promise<void> {
  const turn = ++asks;
  if (!quiet) loading.value = true;
  try {
    const next = await readPeers();
    if (turn > shown && turn > outdated) {
      shown = turn;
      name.value = next.name;
      // The sidebar's own round may be half a minute away.
      const reach = (list?: Peer[]) => list?.map(peer => `${peer.id} ${peer.online} ${peer.granted}`).join();
      if (reach(peers.value) !== reach(next.peers)) machineTurned();
      peers.value = next.peers;
    } else if (turn === asks && !disposed) {
      // Nothing newer is on its way, and what this was asked for is still not known.
      return await load(quiet);
    }
    if (!quiet) error.value = "";
  } catch (cause) {
    if (!quiet) error.value = errorMessage(cause);
  } finally {
    loading.value = false;
  }
  clearTimeout(timer);
  if (!disposed) timer = setTimeout(() => void load(true), 30000);
}
onMounted(() => {
  void load();
  void readTailnet().then(
    status => {
      // Turned on meanwhile: that answer is the newer one.
      tailnet.value ??= status;
    },
    () => {},
  );
  void find();
});
onBeforeUnmount(() => {
  disposed = true;
  clearTimeout(timer);
});

async function makeInvite() {
  inviting.value = true;
  inviteError.value = "";
  try {
    const grant = here.value;
    invite.value = { ...(await invitePeer(grant)), grant };
  } catch (cause) {
    inviteError.value = errorMessage(cause);
  } finally {
    inviting.value = false;
  }
}
async function pair() {
  adding.value = true;
  addError.value = added.value = "";
  try {
    const peer = await requestPairing({ address: link.value, code: code.value, grant: here.value });
    clearFields();
    added.value = peer.name;
    await nextTick();
    // The button just left; what it did is what to read next.
    addStatus.value?.focus();
    await load(true);
  } catch (cause) {
    const said = errorMessage(cause);
    // The server says the name is unknown here: the card explains it, not the line.
    if (said.includes("tailnet name is unknown to this machine")) {
      tailnetUnknownHere.value = true;
      void find();
      void focusPair();
      return;
    }
    addError.value = said;
    await nextTick();
    // Where to put it right: a code is replaced whole, an address corrected.
    if (problem.value?.field === "code") codeField.value?.select();
    else if (problem.value?.field === "address") addressField.value?.focus();
    else void focusPair();
  } finally {
    adding.value = false;
  }
}
/** Why a machine's grant was not changed, said on its own row. */
const grantProblems = ref(new Map<string, Explained>());
async function regrant(peer: Peer, grant: Grant, control?: HTMLElement | null) {
  busy.value.add(peer.id);
  grantProblems.value.delete(peer.id);
  changed();
  try {
    const saved = await regrantPeer(peer.id, grant);
    changed();
    // The list may have been read again meanwhile, and `peer` be of the one before.
    const row = peers.value?.find(other => other.id === peer.id) ?? peer;
    Object.assign(row, saved);
    // Saving it, whatever was chosen, is what was asked for.
    if (row.link === "confirm") row.link = null;
  } catch (cause) {
    grantProblems.value.set(peer.id, explainError(t("change what {name} may do here", { name: peer.name }), cause));
    // What it may do now is the server's to say: an answer that was lost may have been a yes.
    changed();
    await load(true);
  } finally {
    busy.value.delete(peer.id);
  }
  await nextTick();
  // It was disabled meanwhile, which takes the focus off it.
  if (document.activeElement === document.body) control?.focus();
}
/** The answer to whether a machine may use this one; its buttons go with the question, and the grant is what is left. */
const answerLink = (peer: Peer, grant: Grant, event: MouseEvent) =>
  regrant(peer, grant, (event.currentTarget as HTMLElement).closest(".machine-row")?.querySelector("select"));
/** The machines being removed, and why one was not: each said on its own row. */
const removing = ref(new Set<string>()),
  removeProblems = ref(new Map<string, string>());
const peerId = (peer: Peer) => peer.id;
async function remove(peer: Peer) {
  if (confirmRemove.value !== peer.id) {
    confirmRemove.value = peer.id;
    return;
  }
  if (removing.value.has(peer.id)) return;
  removing.value.add(peer.id);
  removeProblems.value.delete(peer.id);
  try {
    await removePeer(peer.id);
    changed();
    delete open.value[peer.id];
    peers.value = peers.value?.filter(other => other.id !== peer.id);
    showToast(t("Removed {name}", { name: peer.name }));
    void load(true);
  } catch (cause) {
    removeProblems.value.set(peer.id, errorMessage(cause));
  } finally {
    // By now the question may be about another machine.
    if (confirmRemove.value === peer.id) confirmRemove.value = undefined;
    removing.value.delete(peer.id);
  }
}
let opened = 0;
const openedAt = new Map<string, number>();
async function toggleSessions(peer: Peer) {
  if (open.value[peer.id]) {
    delete open.value[peer.id];
    return;
  }
  open.value[peer.id] = "loading";
  const turn = ++opened;
  openedAt.set(peer.id, turn);
  const answer = await peerSessions(peer.id).catch((cause: unknown) => ({ error: errorMessage(cause) }));
  // Closed meanwhile, or closed and opened again: this answer is no longer waited for.
  if (open.value[peer.id] && openedAt.get(peer.id) === turn) open.value[peer.id] = answer;
}
/**
 * The other machine's own window, signed in by a ticket good once. The tab is
 * opened before the ticket is asked for, so no popup blocker takes it.
 */
async function openWindow(peer: Peer, sessionId?: string, overTailnet = false) {
  const tab = window.open("", "_blank");
  try {
    const { url } = await openPeer(peer.id, sessionId, overTailnet);
    if (tab) {
      tab.opener = null;
      tab.location.href = url;
    } else window.location.href = url;
  } catch (cause) {
    tab?.close();
    error.value = errorMessage(cause);
  }
}
let finds = 0,
  lastFind: Promise<void> | undefined;
/** Machines paired from the list, and the look that was the last one out then: up to it they are not said to be. */
const pairedSince = new Map<string, number>();
/** Of several looks the last one asked for counts, and whoever waits for an earlier one waits for it. */
const find = (): Promise<void> => (lastFind = look(++finds));
async function look(turn: number): Promise<void> {
  finding.value = true;
  findError.value = undefined;
  let machines: Discovered[] | undefined, problem: Explained | undefined;
  try {
    machines = (await discoverPeers()).filter(machine => machine.tendly);
  } catch (cause) {
    problem = explainError(t("look for machines on your tailnet"), cause, { reads: true });
  }
  if (turn !== finds) return lastFind;
  if (machines) {
    for (const machine of machines) if (turn <= (pairedSince.get(machine.url) ?? 0)) machine.paired = true;
    found.value = machines;
  }
  findError.value = problem;
  finding.value = false;
}
/**
 * Remote access on, and live: the other machine pairs back through it. Turning
 * it on can take a minute or two the first time, while Tailscale issues the
 * certificate.
 */
async function reachable(): Promise<boolean> {
  if (live.value) return true;
  turningOn.value = true;
  try {
    tailnet.value = await switchTailnet(true);
    const until = Date.now() + 180_000;
    while (!disposed && tailnet.value.phase === "starting" && Date.now() < until) {
      await new Promise(resolve => setTimeout(resolve, 1500));
      tailnet.value = await readTailnet();
    }
    return live.value;
  } finally {
    turningOn.value = false;
  }
}
async function pairWith(machine: Discovered) {
  pairing.value = machine.url;
  delete pairErrors.value[machine.url];
  try {
    if (!(await reachable())) {
      pairErrors.value[machine.url] = tailnet.value?.problem?.detail ?? t("Remote access did not turn on here.");
      return;
    }
    await requestPairing({ address: machine.url, grant: here.value, asked: there.value });
    pairedSince.set(machine.url, finds);
    // The list may have been looked up again meanwhile, and `machine` be of the one before.
    (found.value?.find(other => other.url === machine.url) ?? machine).paired = true;
    await load(true);
  } catch (cause) {
    pairErrors.value[machine.url] = errorMessage(cause);
  } finally {
    pairing.value = undefined;
  }
}

const sessionsOf = (listing: RemoteSessions, workspace: string) =>
  listing.sessions.filter(session => session.workspace_id === workspace);
/** Where it is reached; nothing for one that is only away, or that waits, as no address is at fault. */
const address = (peer: Peer) => {
  if (peer.via === "borrowed") return t("Over the connection it made");
  const at = reachedAt(peer);
  if (at) return t(at.key, { host: at.host });
  return peer.online === false || peer.link ? "" : t("No address this machine can reach");
};
/** Its address, version and whether it answers, in one line. */
const summary = (peer: Peer) =>
  [
    address(peer),
    peer.version,
    peerState(peer) === "one-way" && (peer.link === "waiting" || peer.link === "old")
      ? t("Cannot be used from here yet")
      : t(STATE_LABELS[peerState(peer)]),
  ]
    .filter(Boolean)
    .join(" · ");
/** Its addresses that did not do, a line each; words not known here are said as they came. */
const unusedLines = (peer: Peer) =>
  unusedAddresses(peer).map(({ key, at, problem }) => {
    const why = machineProblem(problem, t);
    return t(key, { address: t(at.key, { host: at.host }), why: why.original || why.text });
  });
const STATE_LABELS = { online: "Reachable", offline: "Unreachable", "one-way": "Calls here only" } as const;
</script>

<template>
  <section class="machines-page">
    <div class="settings-lead">
      <p>
        {{
          t(
            "Pair other computers that run Tendly, to see their sessions here, open them, and let agents start work on them. Nothing sits in between: each machine keeps its own sessions and decides for itself what the others may do there.",
          )
        }}
      </p>
    </div>
    <p v-if="error" class="inline-error" role="alert">{{ error }}</p>

    <article class="machine-card">
      <header>
        <span class="machine-mark"><Icon name="monitor" :size="17" /></span>
        <strong>{{ t("Paired machines") }}</strong>
        <ActionButton
          class="small-button machine-refresh"
          :busy="loading"
          :aria-label="t('Check again')"
          @click="load()"
        >
          <Icon name="refresh" :size="13" />
        </ActionButton>
      </header>
      <Skeleton v-if="!peers" kind="rows" :count="2" />
      <p v-else-if="!peers.length" class="machine-hint">{{ t("None yet. Add one below.") }}</p>
      <ul v-else class="machine-list">
        <LeavingRows :rows="peers" :row-key="peerId" :busy="[...removing]" v-slot="{ row: peer, leaving }"
          ><li v-leaving="leaving" class="machine-row">
            <div class="machine-line">
              <span :class="['machine-dot', peerState(peer)]" aria-hidden="true" />
              <div class="machine-name">
                <strong>{{ peer.name }}</strong>
                <small :title="peer.url ?? undefined">{{ summary(peer) }}</small>
              </div>
              <div class="machine-buttons">
                <button
                  v-if="peer.url || peer.online || open[peer.id]"
                  type="button"
                  class="small-button"
                  :aria-expanded="!!open[peer.id]"
                  @click="toggleSessions(peer)"
                >
                  <Icon name="chevron" :size="12" :class="{ turned: open[peer.id] }" />{{ t("Sessions") }}
                </button>
                <button
                  v-if="peer.granted === 'control' && peer.url"
                  type="button"
                  class="small-button"
                  @click="openWindow(peer)"
                >
                  <Icon name="arrow" :size="12" />{{ t("Open its window") }}
                </button>
                <button
                  v-if="peer.granted === 'control' && peer.tailnet_url"
                  type="button"
                  class="small-button"
                  data-over-tailnet
                  :title="t('For a browser that cannot open its address on the LAN')"
                  @click="openWindow(peer, undefined, true)"
                >
                  {{ t("Open over Tailscale") }}
                </button>
              </div>
            </div>
            <p v-for="note in routeNotes(peer)" :key="note" class="machine-hint machine-route">{{ t(note) }}</p>
            <p v-if="peer.link === 'waiting'" class="machine-hint machine-route" data-link="waiting">
              {{
                t("Waiting to be allowed on {machine}: press “Allow” in its Settings → Machines.", {
                  machine: peer.name,
                })
              }}
            </p>
            <p v-else-if="peer.link === 'old'" class="machine-hint machine-route" data-link="old">
              {{ t("This machine cannot reach it. Once Tendly on that computer is updated, both can use each other.") }}
            </p>
            <p
              v-if="peer.online && peer.granted === 'control' && !opensWindow(peer)"
              class="machine-hint machine-route"
              data-no-window
            >
              {{ t("A browser cannot reach this computer. Open its sessions here.") }}
            </p>
            <div v-if="peer.link === 'confirm'" class="inline-notice machine-confirm" data-link="confirm">
              <span>{{
                t(
                  peer.grant === "control"
                    ? "{machine} can use this computer over the connection this computer makes, once you allow it. You once gave it “{grant}”: it can start sessions here, use terminals and read the files in sessions."
                    : "{machine} can use this computer over the connection this computer makes, once you allow it. You once gave it “{grant}”: it can start sessions here, follow them, and run its tickets.",
                  { machine: peer.name, grant: t(GRANT_LABELS[peer.grant]) },
                )
              }}</span>
              <span class="machine-confirm-actions">
                <button
                  type="button"
                  class="small-button"
                  :disabled="busy.has(peer.id) || removing.has(peer.id)"
                  @click="answerLink(peer, peer.grant, $event)"
                >
                  {{ t("Allow") }}
                </button>
                <button
                  type="button"
                  class="small-button"
                  :disabled="busy.has(peer.id) || removing.has(peer.id)"
                  @click="answerLink(peer, 'view', $event)"
                >
                  {{ t("Let it only look") }}
                </button>
              </span>
            </div>
            <MachineProblem
              v-if="peer.problem && peer.link !== 'waiting'"
              class="machine-problem"
              :problem="peer.problem"
            />
            <p v-for="line in unusedLines(peer)" :key="line" class="machine-hint machine-route" data-unused>
              {{ line }}
            </p>
            <p v-if="ticketsLine(peer, t) || peer.tickets_running" class="machine-hint machine-route machine-tickets">
              <span v-if="peer.tickets_running" data-tickets-running>{{
                t(peer.tickets_running === 1 ? "1 ticket running there" : "{n} tickets running there", {
                  n: String(peer.tickets_running),
                })
              }}</span><span v-if="ticketsLine(peer, t)" :data-takes-tickets="ticketsLine(peer, t)!.ok">{{
                ticketsLine(peer, t)!.text
              }}</span>
            </p>
            <p v-if="removeProblems.has(peer.id)" class="machine-problem" role="alert">
              {{ t("Not removed: {reason}", { reason: removeProblems.get(peer.id)! }) }}
            </p>
            <div class="machine-grants">
              <label>
                <span>{{ t("It may, here") }}</span>
                <select
                  :value="peer.grant"
                  :disabled="busy.has(peer.id) || removing.has(peer.id)"
                  @change="
                    regrant(
                      peer,
                      ($event.target as HTMLSelectElement).value as Grant,
                      $event.target as HTMLSelectElement,
                    )
                  "
                >
                  <option v-for="grant in GRANTS" :key="grant" :value="grant">{{ t(GRANT_LABELS[grant]) }}</option>
                </select>
              </label>
              <span class="machine-granted"
                >{{ t("You may, there") }}:
                <b>{{ peer.granted ? t(GRANT_LABELS[peer.granted]) : t("Unknown") }}</b></span
              >
              <span class="machine-remove">
                <ActionButton
                  :class="['small-button', { danger: confirmRemove === peer.id || removing.has(peer.id) }]"
                  :busy="removing.has(peer.id)"
                  :busy-label="t('Removing…')"
                  :disabled="busy.has(peer.id) || removing.has(peer.id)"
                  @click="remove(peer)"
                >
                  {{ confirmRemove === peer.id ? t("Remove, on both sides") : t("Remove") }}
                </ActionButton>
                <button
                  v-if="confirmRemove === peer.id || removing.has(peer.id)"
                  type="button"
                  class="small-button"
                  :disabled="removing.has(peer.id)"
                  @click="confirmRemove = undefined"
                >
                  {{ t("Cancel") }}
                </button>
              </span>
            </div>
            <InlineError
              v-if="grantProblems.has(peer.id)"
              :error="grantProblems.get(peer.id)!"
              dismissible
              @dismiss="grantProblems.delete(peer.id)"
            />
            <div v-if="open[peer.id]" class="machine-sessions">
              <Skeleton v-if="open[peer.id] === 'loading'" kind="rows" :count="2" />
              <p v-else-if="'error' in (open[peer.id] as object)" class="inline-error">
                {{ (open[peer.id] as { error: string }).error }}
              </p>
              <template v-else>
                <p v-if="!(open[peer.id] as RemoteSessions).sessions.length" class="machine-hint">
                  {{ t("No sessions there.") }}
                </p>
                <p v-else-if="peer.granted !== 'control'" class="machine-hint" data-view-only>
                  {{
                    t("To open these here, give this computer “Full control” in {machine}'s Settings → Machines.", {
                      machine: peer.name,
                    })
                  }}
                </p>
                <div
                  v-for="workspace in (open[peer.id] as RemoteSessions).workspaces"
                  :key="workspace.id"
                  v-show="sessionsOf(open[peer.id] as RemoteSessions, workspace.id).length"
                  class="machine-workspace"
                >
                  <span class="machine-workspace-name"><Icon name="folder" :size="13" />{{ workspace.name }}</span>
                  <ul>
                    <li v-for="session in sessionsOf(open[peer.id] as RemoteSessions, workspace.id)" :key="session.id">
                      <i :class="['machine-activity', remoteState(session)]" aria-hidden="true" />
                      <span class="machine-session-title">{{ session.title }}</span>
                      <small
                        >{{ t(REMOTE_STATE_LABELS[remoteState(session)]) }} · {{ providerLabel(session.provider)
                        }}<template v-if="session.branch"> · {{ session.branch }}</template></small
                      >
                      <button
                        v-if="peer.granted === 'control'"
                        type="button"
                        class="small-button"
                        @click="
                          peer.via === 'borrowed'
                            ? emit('openSession', { id: peer.id, name: peer.name }, session)
                            : openWindow(peer, session.id)
                        "
                      >
                        {{ t("Open") }}
                      </button>
                    </li>
                  </ul>
                </div>
              </template>
            </div>
          </li></LeavingRows
        >
      </ul>
    </article>

    <!-- Below a list whose length is not known before it answers. -->
    <article v-if="peers || error" class="machine-card machine-add">
      <header>
        <span class="machine-mark"><Icon name="plus" :size="16" /></span><strong>{{ t("Add a machine") }}</strong>
      </header>

      <div :class="['pair-link', { apart, ready: apart && !needsTailscale }]">
        <div
          :class="['pair-box', 'field-box', { dragging }]"
          role="group"
          :aria-label="t('Pair with the other machine\'s link')"
          @paste="takeTransfer"
          @drop="takeTransfer"
          @dragover="dragOver"
          @dragleave="dragLeave"
          @focusout="leaveField"
        >
          <div :class="['pair-field', 'pair-address', { bad: problem?.field === 'address' }]">
            <Icon name="clipboard" :size="16" />
            <label :for="`${uid}-address`">{{ apart ? t("Address") : t("Invite link or address") }}</label>
            <input
              :id="`${uid}-address`"
              ref="addressField"
              v-model="link"
              type="text"
              inputmode="url"
              spellcheck="false"
              autocomplete="off"
              autocapitalize="off"
              :title="apart ? link : undefined"
              :placeholder="apart ? '192.168.0.5:28789' : t('Paste the other machine\'s invite link')"
              :readonly="held"
              :aria-invalid="problem?.field === 'address' || undefined"
              :aria-describedby="addError ? `${uid}-error` : undefined"
              @input="edited"
              @keydown.enter="submitField"
            />
          </div>
          <div :class="['pair-field', 'pair-code', { bad: problem?.field === 'code' }]" :inert="!apart">
            <label :for="`${uid}-code`">{{ t("Invite code") }}</label>
            <input
              :id="`${uid}-code`"
              ref="codeField"
              v-model="code"
              type="text"
              spellcheck="false"
              autocomplete="off"
              autocapitalize="characters"
              placeholder="AB12CD34EF56"
              :readonly="held"
              :aria-invalid="problem?.field === 'code' || undefined"
              :aria-describedby="addError ? `${uid}-error` : undefined"
              @input="edited"
              @keydown.enter="submitField"
            />
          </div>
          <button
            type="button"
            class="icon-button pair-clear"
            :inert="!apart"
            :aria-disabled="held"
            :aria-label="t('Clear and start over')"
            :title="t('Clear and start over')"
            @click="startOver"
          >
            <Icon name="close" :size="14" />
          </button>
        </div>
        <ActionButton
          ref="pairButton"
          class="primary-button pair-go"
          :inert="!apart || needsTailscale"
          :disabled="!linkOk"
          :busy="held"
          :busy-label="checkingBack ? t('Checking…') : t('Pairing…')"
          @keydown.enter="$event.repeat && $event.preventDefault()"
          @click="submit"
        >
          {{ t("Pair") }}
        </ActionButton>

        <div v-if="addError" :id="`${uid}-error`" class="inline-error pair-error" role="alert">
          <strong>{{ t(problem!.title) }}</strong>
          <span>{{ t(pairReason(addError)) }}</span>
        </div>
        <div v-show="!addError && !needsTailscale" class="pair-note">
          <span ref="addStatus" role="status" tabindex="-1" :class="{ good: added || recognised }">
            <template v-if="adding">{{ t("Pairing with {host}…", { host: linkHost }) }}</template>
            <template v-else-if="added"
              ><Icon name="check" :size="14" />{{ t("Paired with {name}", { name: added }) }}</template
            >
            <template v-else-if="recognised"
              ><Icon name="check" :size="14" />{{
                t("Link recognised. That machine decides what you may do there.")
              }}</template
            >
            <template v-else-if="apart && !looksLikeInvite(link)">{{
              t("Make an invite under Settings → Machines there to see both.")
            }}</template>
          </span>
          <span v-if="!apart && !added" class="pair-by-hand"
            >{{ t("No link?")
            }}<button type="button" class="text-button" @click="typeByHand">
              {{ t("Type the address and the code") }}
            </button></span
          >
        </div>

        <p v-if="oneWay && !needsTailscale" class="machine-hint pair-one-way" role="status">
          {{
            t(
              "It does not matter that the other machine cannot reach this one: it will use the connection this one makes. Both need a version of Tendly that can do this.",
            )
          }}
        </p>

        <div v-if="needsTailscale" class="machine-guide" role="alert">
          <strong><Icon name="globe" :size="15" />{{ t("Connect Tailscale on this machine first") }}</strong>
          <p>
            {{
              t(
                "This link is a tailnet address, {host}. This machine can open it only while Tailscale runs here, signed in to the same tailnet as that machine.",
                { host: linkHost },
              )
            }}
          </p>
          <ol>
            <li>
              {{ t("Open the Tailscale app and connect, or run this on this machine:") }}
              <span class="machine-guide-command"
                ><code>tailscale up</code><CopyButton compact text="tailscale up" :label="t('Copy')"
              /></span>
            </li>
            <li>{{ t("Make sure it is signed in to the tailnet the other machine is on.") }}</li>
            <li>{{ t("Then check again: Tendly pairs as soon as it can reach the other machine.") }}</li>
          </ol>
          <div class="machine-guide-actions">
            <ActionButton
              ref="guideButton"
              class="primary-button"
              :disabled="!linkOk"
              :busy="checkingTailscale || held"
              :busy-label="checkingTailscale || checkingBack ? t('Checking…') : t('Pairing…')"
              @click="submit"
            >
              {{ t("Check again and pair") }}
            </ActionButton>
            <button type="button" class="link-button" @click="emit('remote')">
              {{ t("Set it up in Remote access") }}
            </button>
          </div>
        </div>
      </div>

      <label class="machine-allow">
        <span
          ><strong>{{ t("Once paired, it may do this here") }}</strong
          ><small>{{ t(GRANT_NOTES[here]) }}</small></span
        >
        <select v-model="here" data-grant="here">
          <option v-for="grant in GRANTS" :key="grant" :value="grant">{{ t(GRANT_LABELS[grant]) }}</option>
        </select>
      </label>

      <section class="machine-way machine-tailnet">
        <div class="machine-way-head">
          <strong>{{ t("Machines on your tailnet") }}</strong>
          <ActionButton class="small-button" :busy="finding" :busy-label="t('Looking…')" @click="find">
            <Icon name="search" :size="13" />{{ t("Look again") }}
          </ActionButton>
        </div>
        <p v-if="!findError" class="machine-self">
          <span :class="['machine-dot', { online: live }]" aria-hidden="true" />
          <span v-if="live">{{
            t("This machine is on the tailnet as {name}.", { name: tailnet?.machine?.name ?? "" })
          }}</span>
          <span v-else-if="turningOn">{{
            t(
              "Turning on Remote access here… The first time, Tailscale issues a certificate, which can take a minute or two.",
            )
          }}</span>
          <span v-else>{{
            t("Remote access is off here. Pairing turns it on, so the other machine can reach this one back.")
          }}</span>
        </p>
        <InlineError v-if="findError" :error="findError">
          <button v-if="tailnetUnread" type="button" class="link-button" @click="emit('remote')">
            {{ t("Set it up in Remote access") }}
          </button>
        </InlineError>
        <Skeleton v-else-if="!found" kind="rows" :count="2" :label="t('Looking on your tailnet…')" />
        <p v-else-if="!found.length" class="machine-hint">
          {{ t("No other machine on your tailnet answers as Tendly. Turn on Remote access on it, then look again.") }}
        </p>
        <template v-else>
          <label v-if="asksThere" class="machine-allow">
            <span
              ><strong>{{ t("Once paired, this machine may do this there") }}</strong
              ><small>{{ t("For machines of your Tailscale account, listed here.") }}</small></span
            >
            <select v-model="there" data-grant="there">
              <option v-for="grant in GRANTS" :key="grant" :value="grant">{{ t(GRANT_LABELS[grant]) }}</option>
            </select>
          </label>
          <ul class="machine-found">
            <li v-for="machine in found" :key="machine.url" :data-machine="machine.name">
              <div class="machine-name">
                <strong>{{ machine.name }}</strong><small
                  >{{ machine.os }}<template v-if="machine.version"> · {{ machine.version }}</template></small
                >
              </div>
              <span v-if="foundAction(machine) === 'paired'" class="machine-tag">{{ t("Paired") }}</span>
              <span v-else-if="foundAction(machine) === 'update'" class="machine-tag">{{
                t("Update it to pair")
              }}</span>
              <button
                v-else-if="foundAction(machine) === 'invite'"
                type="button"
                class="small-button"
                :title="t('It is signed in to another Tailscale account.')"
                @click="addressField?.focus()"
              >
                {{ t("Use an invite") }}
              </button>
              <ActionButton
                v-else
                class="secondary-button"
                :busy="pairing === machine.url"
                :busy-label="t('Pairing…')"
                :disabled="!!pairing"
                @click="pairWith(machine)"
              >
                {{ t("Pair") }}
              </ActionButton>
              <p v-if="pairErrors[machine.url]" class="inline-error" role="alert">
                {{ t(pairReason(pairErrors[machine.url]!)) }}
              </p>
            </li>
          </ul>
        </template>
      </section>

      <section class="machine-way machine-invite-side">
        <div class="machine-way-head">
          <strong>{{ t("Invite from here") }}</strong>
          <button type="button" class="secondary-button" :disabled="inviting" @click="makeInvite">
            {{ t("Make invite link") }}
          </button>
        </div>
        <p class="machine-hint">
          {{
            t("Make a link and paste it into Settings → Machines on the other machine. It works once, for 10 minutes.")
          }}
        </p>
        <template v-if="invite">
          <ul class="machine-links">
            <li v-for="{ kind, link: at } in inviteLinks(invite)" :key="at">
              <span v-if="kind" class="machine-link-kind">{{ t(INVITE_LINK_LABELS[kind]) }}</span>
              <div class="machine-invite">
                <code>{{ at }}</code><CopyButton :text="at" :label="t('Copy link')" />
              </div>
            </li>
          </ul>
          <p v-if="inviteLinks(invite).length > 1" class="machine-hint">
            {{ t("All of these are one invite: use the one that machine can reach. The first use spends it.") }}
          </p>
          <p v-if="lacksLan(invite)" class="machine-hint machine-no-lan">
            {{
              t(
                "There is no LAN link, as this machine listens on itself only. To have one, put lan = true in config.toml in the state directory (~/.tendly unless set otherwise), then run tendly restart in a terminal of that machine itself, not in one opened in Tendly; where it is not installed as a service, stopping it and starting it there with tendly --lan does as well. A restart stops the sessions that are running.",
              )
            }}
          </p>
          <p class="machine-hint">
            {{ t("Pairing with this invite lets that machine: {grant}", { grant: t(GRANT_LABELS[invite.grant]) }) }}
          </p>
          <p class="machine-hint">
            {{ t("Or type an address there, the part of a link before #, and this code:") }}
            <code class="machine-code">{{ invite.code }}</code>
          </p>
        </template>
        <p v-if="inviteError" class="inline-error" role="alert">
          {{ inviteError }}
          <button type="button" class="link-button" @click="emit('remote')">{{ t("Remote access") }}</button>
        </p>
      </section>
    </article>
  </section>
</template>

<style scoped>
.machines-page {
  min-width: 0;
  display: grid;
  gap: 14px;
}
.settings-lead {
  margin: 2px 0 2px;
}
.settings-lead p {
  margin: 0;
  font-size: var(--text-sm);
  line-height: 1.7;
  color: var(--ink-soft);
}
.machine-card {
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  padding: 13px 14px 14px;
  background: var(--surface);
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.machine-card header {
  display: flex;
  align-items: center;
  gap: 10px;
}
.machine-card header strong {
  font-size: var(--text-md);
  font-weight: 600;
  color: var(--ink);
}
.machine-mark {
  display: grid;
  place-items: center;
  width: 30px;
  height: 30px;
  border-radius: var(--radius-md);
  background: var(--fill);
  color: var(--ink-soft);
  flex-shrink: 0;
}
.machine-refresh {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.machine-hint {
  margin: 0;
  font-size: var(--text-xs);
  line-height: 1.6;
  color: var(--muted);
}
.machine-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
}
.machine-row {
  padding: 10px 0;
  border-top: 1px solid var(--border);
  display: grid;
  gap: 8px;
}
.machine-line {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
.machine-dot {
  width: 9px;
  height: 9px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--line-strong);
}
.machine-dot.online {
  background: var(--teal);
}
.machine-dot.offline {
  background: var(--danger-ink);
}
.machine-name {
  display: flex;
  flex-direction: column;
  min-width: 0;
  flex: 1;
}
.machine-name strong {
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.machine-name small {
  font-size: var(--text-xs);
  color: var(--muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.machine-buttons {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}
.machine-buttons .small-button {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.machine-buttons svg {
  transition: transform var(--duration-fast);
}
.machine-buttons svg.turned {
  transform: rotate(90deg);
}
/* Beside its buttons there is no room for the address in use. */
@media (max-width: 480px) {
  .machine-line {
    flex-wrap: wrap;
  }
  .machine-line .machine-buttons {
    flex: 0 0 100%;
    flex-wrap: wrap;
  }
}
.machine-problem {
  margin: 0 0 0 19px;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--danger-ink);
}
.machine-confirm {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
  margin: 0 0 0 19px;
}
.machine-confirm > span:first-child {
  flex: 1 1 260px;
  min-width: 0;
}
.machine-confirm-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.machine-grants {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 16px;
  margin-left: 19px;
  font-size: var(--text-xs);
  color: var(--ink-soft);
}
.machine-grants label {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.machine-granted b {
  font-weight: 600;
  color: var(--ink);
}
.machine-remove {
  margin-left: auto;
  display: inline-flex;
  gap: 6px;
}
.small-button.danger {
  color: var(--danger-ink);
  border-color: var(--danger-line);
}
.machine-sessions {
  margin-left: 19px;
  padding: 8px 10px;
  border-radius: var(--radius-md);
  background: var(--fill);
  display: grid;
  gap: 8px;
}
.machine-workspace-name {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--ink-soft);
}
.machine-workspace ul {
  list-style: none;
  margin: 4px 0 0;
  padding: 0;
  display: grid;
  gap: 2px;
}
.machine-workspace li {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 30px;
  min-width: 0;
  font-size: var(--text-sm);
}
.machine-session-title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--ink);
}
.machine-workspace li small {
  flex-shrink: 0;
  font-size: var(--text-xs);
  color: var(--muted);
}
.machine-workspace li .small-button {
  margin-left: auto;
}
.machine-activity {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--line-strong);
}
.machine-activity.working {
  background: var(--accent);
}
/* As for the sessions here: nothing under way, no mark. */
.machine-activity:is(.idle, .open) {
  background: none;
}
.machine-activity.waiting {
  background: var(--warn);
}
.machine-activity.failed {
  background: var(--danger);
}
/* Laid out by its own width: beside the section list it can be as narrow as on a phone. */
.machine-add {
  container: machine-add / inline-size;
  gap: 14px;
}
.machine-add .inline-error {
  margin: 0;
}
.machine-row > .explained-error {
  margin: 0 0 0 19px;
}
/* The address keeps its place; the code, clearing and Pair open beside it. */
.pair-link {
  --pair-height: 50px;
  display: grid;
  grid-template-columns: minmax(0, 1fr) 0px;
  min-width: 0;
  transition:
    grid-template var(--duration-normal) var(--ease-out),
    column-gap var(--duration-normal) var(--ease-out);
}
.pair-link.ready {
  grid-template-columns: minmax(0, 1fr) calc(88px * var(--text-scale));
  column-gap: 8px;
}
.pair-error,
.pair-note,
.pair-one-way,
.pair-link > .machine-guide {
  grid-column: 1 / -1;
  margin-top: 8px;
}
.machine-add .pair-error {
  margin-top: 8px;
}
.pair-box {
  display: grid;
  grid-template: var(--pair-height) / minmax(0, 1fr) 0px 0px;
  min-width: 0;
  overflow: hidden;
  border-radius: var(--radius-md);
  background: var(--elevated);
  border: 1px solid var(--line-strong);
  transition:
    grid-template var(--duration-normal) var(--ease-out),
    border-color var(--duration-fast),
    background var(--duration-normal);
}
.apart > .pair-box {
  grid-template-columns: minmax(0, 1fr) calc(128px * var(--text-scale)) 36px;
}
.pair-box.dragging {
  background: var(--accent-soft);
}
.pair-field {
  position: relative;
  min-width: 0;
  border-radius: var(--radius-md);
}
.pair-field > svg {
  position: absolute;
  top: 17px;
  left: 13px;
  --icon-color: var(--muted);
  pointer-events: none;
  transition: opacity var(--duration-fast);
}
.pair-field > label {
  position: absolute;
  top: 8px;
  left: 12px;
  font-size: var(--text-xs);
  line-height: 16px;
  color: var(--muted);
  white-space: nowrap;
  pointer-events: none;
  opacity: 0;
  transition: opacity var(--duration-normal);
}
.pair-field > input {
  width: 100%;
  height: 100%;
  padding: 0 12px 0 40px;
  border: 0;
  border-radius: inherit;
  background: none;
  font-size: var(--text-sm);
  color: var(--ink);
  text-overflow: ellipsis;
  transition: padding var(--duration-normal) var(--ease-out);
}
.pair-field > input::placeholder {
  color: var(--faint);
  opacity: 1;
}
.pair-link:not(.apart) .pair-address > input::placeholder {
  font-size: var(--text-md);
  color: var(--muted);
}
.apart .pair-field > svg {
  opacity: 0;
}
.apart .pair-field > label {
  opacity: 1;
}
.apart .pair-field > input {
  padding: 20px 12px 4px;
}
.pair-box:has(> .bad) {
  border-color: var(--danger);
}
.pair-field.bad > label {
  color: var(--danger-ink);
}
.pair-code,
.pair-clear,
.pair-go {
  visibility: hidden;
  opacity: 0;
  transition: opacity var(--duration-normal);
}
.apart .pair-code,
.apart .pair-clear,
.ready > .pair-go {
  visibility: visible;
  opacity: 1;
}
.pair-code::before {
  content: "";
  position: absolute;
  top: 12px;
  bottom: 12px;
  left: 0;
  width: 1px;
  background: var(--line);
}
.pair-code > input {
  font-family: var(--mono);
  text-transform: uppercase;
}
.pair-clear {
  place-self: center;
  color: var(--muted);
}
.pair-clear:focus-visible {
  outline-offset: -2px;
}
.pair-go {
  min-width: 0;
  min-height: 0;
  padding: 0;
  overflow: hidden;
  font-size: var(--text-md);
}
.ready > .pair-go:disabled:not(.is-busy) {
  opacity: 0.45;
}
.pair-error {
  display: grid;
  gap: 2px;
}
.pair-error strong {
  font-weight: 600;
}
.pair-error span {
  font-size: var(--text-xs);
}
/* One line, whatever it says, so that what is under it stays put. */
.pair-note {
  display: flex;
  min-height: 20px;
  font-size: var(--text-xs);
  line-height: 20px;
  color: var(--muted);
}
.pair-note [role="status"] {
  outline: none;
}
.pair-note [role="status"].good {
  color: var(--ok-ink);
}
.pair-note [role="status"] svg {
  margin-right: 5px;
  vertical-align: -2px;
}
.pair-by-hand {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.pair-by-hand > .text-button {
  padding: 0;
}
.machine-allow {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 14px;
  min-width: 0;
}
.machine-allow > span {
  display: grid;
  gap: 2px;
  flex: 1 1 220px;
  min-width: 0;
}
.machine-allow strong {
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
}
.machine-allow small {
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--muted);
}
.machine-allow select {
  flex: 0 1 190px;
}
.machine-way {
  display: grid;
  gap: 8px;
  min-width: 0;
  padding-top: 14px;
  border-top: 1px solid var(--border);
}
/* As high while it looks as with a short answer, so what is below stays: the
   two rows it holds, and this machine's own line, which takes two on a phone. */
.machine-tailnet {
  align-content: start;
  min-height: calc(125px + 2 * 1.6 * var(--text-xs));
}
.machine-way-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  min-height: 30px;
}
.machine-way-head > strong {
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
}
/* A quiet button's words, not its unseen edge, line up with the rest. */
.machine-way-head > .small-button,
.machine-found .small-button {
  margin-right: -8px;
}
.machine-guide .link-button {
  font-size: var(--text-xs);
}
.machine-add .secondary-button {
  min-height: 30px;
  padding: 0 12px;
  border-color: var(--line-strong);
  color: var(--ink);
}
@container machine-add (max-width: 480px) {
  /* One under the other, with what went wrong between the fields and Pair. */
  .pair-link,
  .pair-link.ready {
    grid-template-columns: minmax(0, 1fr);
    column-gap: 0;
  }
  .pair-go {
    order: 1;
    height: 0;
    transition:
      opacity var(--duration-normal),
      height var(--duration-normal) var(--ease-out);
  }
  .ready > .pair-go {
    height: 44px;
    margin-top: 10px;
  }
  .pair-box {
    grid-template: var(--pair-height) 0px / minmax(0, 1fr) 0px;
  }
  .apart > .pair-box {
    grid-template: var(--pair-height) var(--pair-height) / minmax(0, 1fr) 40px;
  }
  .pair-code {
    grid-area: 2 / 1 / 3 / 3;
  }
  .pair-clear {
    grid-area: 1 / 2;
  }
  .pair-code::before {
    inset: 0 12px auto;
    width: auto;
    height: 1px;
  }
  .machine-allow select {
    flex: 1 1 100%;
  }
}
@media (pointer: coarse) {
  /* Below 16px, iOS zooms the page to a field it focuses. */
  .pair-field > input {
    font-size: var(--input-text);
  }
  .machine-add .secondary-button {
    min-height: 40px;
  }
  .machine-add .pair-clear {
    width: 40px;
    height: 40px;
  }
}
.machine-self {
  margin: 0;
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: var(--text-xs);
  line-height: 1.6;
  color: var(--ink-soft);
}
.machine-found li .primary-button {
  min-height: 30px;
  padding: 0 12px;
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.machine-found li .inline-error {
  flex-basis: 100%;
  margin: 0 0 6px;
}
.machine-guide {
  display: grid;
  gap: 8px;
  padding: 12px 13px;
  border: 1px solid var(--warn-line);
  border-radius: var(--radius-md);
  background: var(--warn-soft);
}
.machine-guide > strong {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: var(--text-sm);
  color: var(--warn-ink);
}
.machine-guide p,
.machine-guide ol {
  margin: 0;
  font-size: var(--text-xs);
  line-height: 1.7;
  color: var(--ink-soft);
}
.machine-guide ol {
  padding-left: 18px;
}
.machine-guide-command {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  vertical-align: middle;
}
.machine-guide-command code {
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  background: var(--surface);
  font-family: var(--mono);
  font-size: var(--text-xs);
}
.machine-guide-actions {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
}
.machine-card select {
  height: 32px;
  padding: 0 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--surface);
  font: inherit;
  font-size: var(--text-sm);
  color: var(--ink);
}
.machine-grants select {
  height: 28px;
  font-size: var(--text-xs);
}
.machine-route {
  margin-left: 19px;
}
.machine-tickets {
  display: flex;
  flex-wrap: wrap;
  gap: 0 6px;
  overflow-wrap: anywhere;
}
.machine-tickets > span + span::before {
  content: "·";
  margin-right: 6px;
}
.machine-links {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
  gap: 10px;
  min-width: 0;
}
.machine-links > li {
  display: grid;
  gap: 4px;
  min-width: 0;
}
.machine-link-kind {
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--ink-soft);
}
.machine-invite {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.machine-invite code {
  flex: 1;
  min-width: 0;
  overflow-x: auto;
  white-space: nowrap;
  padding: 7px 9px;
  border-radius: var(--radius-sm);
  background: var(--fill);
  font-size: var(--text-xs);
  color: var(--ink);
}
.link-button {
  border: 0;
  background: none;
  padding: 0;
  font: inherit;
  color: var(--accent);
  text-decoration: underline;
  cursor: pointer;
}
.machine-found {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
}
.machine-found li {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 10px;
  min-height: 44px;
  padding: 5px 0;
  border-top: 1px solid var(--border);
  font-size: var(--text-sm);
}
.machine-found li strong {
  font-weight: 600;
  color: var(--ink);
}
.machine-found li small {
  font-size: var(--text-xs);
  color: var(--muted);
}
.machine-found li > .machine-name {
  flex: 1;
}
.machine-tag {
  font-size: var(--text-xs);
  color: var(--muted);
}
@media (max-width: 700px) {
  .machine-remove {
    margin-left: 0;
  }
}
</style>
