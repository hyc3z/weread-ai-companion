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

  const outer = overlay.outer_rect_css;
  const outerW = Math.max(0, outer.x2 - outer.x1);
  const outerH = Math.max(0, outer.y2 - outer.y1);

  return (
    <div className="pointer-events-none relative h-full w-full bg-transparent">
      {/* Subtle per-line highlight bands */}
      {overlay.line_rects_css.map((r, idx) => (
        <div
          key={idx}
          className="overlay-animate absolute rounded-[4px] bg-amber-300/18"
          style={{
            left: `${r.x1}px`,
            top: `${r.y1}px`,
            width: `${Math.max(0, r.x2 - r.x1)}px`,
            height: `${Math.max(0, r.y2 - r.y1)}px`,
          }}
        />
      ))}

      {/* Soft rounded outer paragraph highlight frame */}
      <div
        className="overlay-animate absolute rounded-lg border-2 border-amber-500/85 bg-amber-400/10 shadow-[0_0_0_2px_rgba(251,191,36,0.22)]"
        style={{
          left: `${Math.max(2, outer.x1 - 4)}px`,
          top: `${Math.max(2, outer.y1 - 3)}px`,
          width: `${outerW + 8}px`,
          height: `${outerH + 6}px`,
        }}
      />
    </div>
  );
}
