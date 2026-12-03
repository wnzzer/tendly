<script setup lang="ts">
/**
 * The super agent (docs/super-agent.md, prototype in
 * docs/assets/super-agent-prototype.html): the brain's conversation, what
 * waits for the person above it, and the tickets in a drawer beside it.
 * State stays in compact rows the conversation cannot wash away.
 */
import { computed, inject, nextTick, onBeforeUnmount, onMounted, provide, ref, watch } from "vue";
import TicketDetails from "./TicketDetails.vue";
import type { TicketConfiguration } from "./orchestrator";
import { profileUsable } from "./profile-preferences";
