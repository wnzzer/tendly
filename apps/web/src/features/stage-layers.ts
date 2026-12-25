import type { SegmentStage } from "./orchestrator";

/** Where each stage of a StageBar ends, first to last, and the stretch that is running, as shares of the whole. */
export function stageLayers(segments: readonly { stage: SegmentStage; share: number }[]) {
  let end = 0;
  const layers = (["delivered", "review", "running"] as const).map(stage => {
    end = Math.min(1, end + (segments.find(segment => segment.stage === stage)?.share ?? 0));
    return { stage, end };
  });
  const start = layers[1].end;
  return { layers, flow: { start, share: end - start } };
}
