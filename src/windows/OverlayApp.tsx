import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { OverlayPayload } from "../types/capture";

export function OverlayApp() {
  const [overlay, setOverlay] = useState<OverlayPayload | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;

    invoke<OverlayPayload | null>("get_latest_overlay")
      .then((initial) => {
        if (initial) setOverlay(initial);
      })
      .catch(() => {});

    listen<OverlayPayload>("companion://overlay", (event) => {
      setOverlay(event.payload);
    }).then((fn) => {
      unlisten = fn;
    });

    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  if (!overlay || !overlay.visible) {
    return null;
  }

  // Live drag selection preview rectangle during `Alt + Left Drag`
  if (overlay.drag_preview_rect_css) {
    const d = overlay.drag_preview_rect_css;
    return (
      <div className="pointer-events-none relative h-full w-full bg-transparent">
        <div
          className="absolute rounded-md border-2 border-sky-500/85 bg-sky-400/18 shadow-[0_0_0_2px_rgba(14,165,233,0.18)]"
          style={{
            left: `${d.x1}px`,
            top: `${d.y1}px`,
            width: `${Math.max(0, d.x2 - d.x1)}px`,
            height: `${Math.max(0, d.y2 - d.y1)}px`,
          }}
        />
      </div>
    );
  }

  const isSpanMode = overlay.mode === "span";
  const blocks =
    overlay.blocks && overlay.blocks.length > 0
      ? overlay.blocks
      : [
          {
            block_id: 0,
            column: "single" as const,
            is_auto_stitched: false,
            outer_rect_css: overlay.outer_rect_css,
            line_rects_css: overlay.line_rects_css,
          },
        ];

  return (
    <div className="pointer-events-none relative h-full w-full bg-transparent">
      {/* Layer 2: Multi-block paragraph / Block Context highlight frames */}
      {blocks.map((blk) => {
        const outer = blk.outer_rect_css;
        const outerW = Math.max(0, outer.x2 - outer.x1);
        const outerH = Math.max(0, outer.y2 - outer.y1);

        return (
          <div key={blk.block_id}>
            {blk.line_rects_css.map((r, idx) => (
              <div
                key={`${blk.block_id}-line-${idx}`}
                className={`overlay-animate absolute rounded-[4px] ${
                  isSpanMode ? "bg-amber-300/10" : "bg-amber-300/18"
                }`}
                style={{
                  left: `${r.x1}px`,
                  top: `${r.y1}px`,
                  width: `${Math.max(0, r.x2 - r.x1)}px`,
                  height: `${Math.max(0, r.y2 - r.y1)}px`,
                }}
              />
            ))}

            <div
              className={`overlay-animate absolute rounded-lg ${
                isSpanMode
                  ? "border border-dashed border-amber-500/70 bg-amber-400/6"
                  : blk.is_auto_stitched
                    ? "border-2 border-dashed border-amber-500/85 bg-amber-400/10 shadow-[0_0_0_2px_rgba(251,191,36,0.18)]"
                    : "border-2 border-amber-500/85 bg-amber-400/10 shadow-[0_0_0_2px_rgba(251,191,36,0.22)]"
              }`}
              style={{
                left: `${Math.max(1, outer.x1 - 4)}px`,
                top: `${Math.max(1, outer.y1 - 3)}px`,
                width: `${outerW + 8}px`,
                height: `${outerH + 6}px`,
              }}
            />
          </div>
        );
      })}

      {/* Layer 1: Vivid cyan/blue highlight over focused words/sentences in `span` mode */}
      {isSpanMode &&
        overlay.focus_rects_css.map((r, idx) => (
          <div
            key={`focus-${idx}`}
            className="overlay-animate absolute rounded-[4px] border border-sky-500/90 bg-sky-400/28 shadow-[0_0_0_1px_rgba(14,165,233,0.22)]"
            style={{
              left: `${r.x1 - 1}px`,
              top: `${r.y1 - 1}px`,
              width: `${Math.max(0, r.x2 - r.x1) + 2}px`,
              height: `${Math.max(0, r.y2 - r.y1) + 2}px`,
            }}
          />
        ))}
    </div>
  );
}
