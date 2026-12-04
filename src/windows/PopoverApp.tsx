import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  BookOpen,
  Layers,
  Layers2,
  Pin,
  PinOff,
  Send,
  Sparkles,
  X,
} from "lucide-react";
import { QuoteHeader } from "../components/QuoteHeader";
import type { CompanionStatus, SelectionPayload } from "../types/capture";

const PHASE2_QUICK_CHIPS = [
  "通俗解释",
  "提炼核心论点",
  "举个现实案例",
  "结合前文解释",
  "批判性思考",
];

export function PopoverApp() {
  const [appVersion, setAppVersion] = useState<string>("0.1.0");
  const [selection, setSelection] = useState<SelectionPayload | null>(null);
  const [appendMode, setAppendMode] = useState<boolean>(false);
  const [autoStitch, setAutoStitch] = useState<boolean>(true);
  const [editedText, setEditedText] = useState<string>("");
  const [draftQuestion, setDraftQuestion] = useState<string>("");
  const [showContextPreview, setShowContextPreview] = useState(false);

  const syncSelection = (payload: SelectionPayload) => {
    setSelection(payload);
    setAppendMode(payload.append_mode);
    setAutoStitch(payload.auto_stitch_cross_column);
    setEditedText(
      payload.selection_mode === "span" && payload.focus_text
        ? payload.focus_text
        : payload.block_context || payload.paragraph_text,
    );
  };

  useEffect(() => {
    let unlisten: (() => void) | undefined;

    invoke<CompanionStatus>("get_companion_status")
      .then((status) => {
        if (status?.app_version) setAppVersion(status.app_version);
        if (typeof status?.append_mode === "boolean") setAppendMode(status.append_mode);
        if (typeof status?.auto_stitch_cross_column === "boolean") {
          setAutoStitch(status.auto_stitch_cross_column);
        }
      })
      .catch(() => {});

    invoke<SelectionPayload | null>("get_latest_selection")
      .then((initial) => {
        if (initial) {
          syncSelection(initial);
        }
      })
      .catch(() => {});

    listen<SelectionPayload>("companion://selection", (event) => {
      syncSelection(event.payload);
      setShowContextPreview(false);
    }).then((fn) => {
      unlisten = fn;
    });

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        invoke("hide_companion_windows").catch(() => {});
      }
    };
    window.addEventListener("keydown", onKeyDown);

    return () => {
      if (unlisten) unlisten();
      window.removeEventListener("keydown", onKeyDown);
    };
  }, []);

  const handleTogglePin = async () => {
    const nextPinned = !(selection?.pinned ?? false);
    const updated = await invoke<SelectionPayload | null>("set_popover_pinned", {
      pinned: nextPinned,
    }).catch(() => null);
    if (updated) {
      syncSelection(updated);
    } else if (selection) {
      setSelection({ ...selection, pinned: nextPinned });
    }
  };

  const handleToggleAppendMode = async () => {
    const next = !appendMode;
    setAppendMode(next);
    const updated = await invoke<SelectionPayload | null>("set_append_mode", {
      enabled: next,
    }).catch(() => null);
    if (updated) {
      syncSelection(updated);
    } else if (selection) {
      setSelection({ ...selection, append_mode: next });
    }
  };

  const handleToggleAutoStitch = async () => {
    const next = !autoStitch;
    setAutoStitch(next);
    const updated = await invoke<SelectionPayload | null>("set_auto_stitch", {
      enabled: next,
    }).catch(() => null);
    if (updated) {
      syncSelection(updated);
    } else if (selection) {
      setSelection({ ...selection, auto_stitch_cross_column: next });
    }
  };

  const handleClose = () => {
    invoke("hide_companion_windows").catch(() => {});
  };

  const handleAdjustLines = async (deltaTop: number, deltaBottom: number) => {
    const updated = await invoke<SelectionPayload | null>("adjust_paragraph_lines", {
      deltaTop,
      deltaBottom,
    }).catch(() => null);
    if (updated) {
      syncSelection(updated);
    }
  };

  const handleRemoveBlock = async (blockId: number) => {
    const updated = await invoke<SelectionPayload | null>("remove_selected_block", {
      blockId,
    }).catch(() => null);
    if (updated) {
      syncSelection(updated);
    }
  };

  const handleClearStackedBlocks = async () => {
    const updated = await invoke<SelectionPayload | null>("clear_stacked_blocks").catch(() => null);
    if (updated) {
      syncSelection(updated);
    }
  };

  const handleSetFocusSpan = async (focusText: string | null) => {
    const updated = await invoke<SelectionPayload | null>("set_focus_span", {
      focusText,
    }).catch(() => null);
    if (updated) {
      syncSelection(updated);
    }
  };

  const handleDemo = () => {
    invoke("trigger_demo_selection").catch(() => {});
  };

  const pinned = selection?.pinned ?? false;
  const isSpanMode = selection?.selection_mode === "span" && Boolean(selection.focus_text);
  const blockContextLen = (selection?.block_context || selection?.paragraph_text || "").length;
  const questionPlaceholder = isSpanMode
    ? `针对聚焦词句（${editedText.length} 字，附带 ${blockContextLen} 字所属段落上下文）提问（Phase 2）...`
    : `针对当前选段（${editedText.length} 字${
        (selection?.blocks?.length ?? 0) > 1 ? `，共 ${selection!.blocks.length} 块` : ""
      }）输入问题（Phase 2）...`;

  return (
    <div className="flex h-full w-full flex-col overflow-hidden rounded-2xl border border-slate-200/90 bg-white/96 text-slate-800 shadow-2xl backdrop-blur-xl">
      {/* Draggable Title Bar */}
      <header
        data-tauri-drag-region
        className="flex shrink-0 cursor-move items-center justify-between border-b border-slate-100 bg-gradient-to-r from-slate-50/95 to-amber-50/40 px-3.5 py-2.5"
      >
        <div data-tauri-drag-region className="flex min-w-0 items-center gap-2">
          <div className="flex h-6 w-6 shrink-0 items-center justify-center rounded-lg bg-gradient-to-br from-blue-600 to-teal-600 text-white shadow-xs">
            <BookOpen className="h-3.5 w-3.5" />
          </div>
          <div data-tauri-drag-region className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="text-[12.5px] font-semibold tracking-tight text-slate-800">
                WeRead 陪读助手
              </span>
              <span className="rounded bg-blue-50 px-1.5 py-0.2 text-[10px] font-medium text-blue-700">
                v{appVersion}
              </span>
            </div>
            {selection?.window_title && (
              <p className="truncate text-[10.5px] text-slate-400" title={selection.window_title}>
                {selection.window_title}
              </p>
            )}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            onClick={handleToggleAppendMode}
            title={
              appendMode
                ? "叠加模式已开启：普通 Alt+左键也会追加段落（点击关闭）"
                : "开启叠加模式：普通 Alt+左键自动叠加段落，无需按 Shift"
            }
            className={`inline-flex items-center gap-1 rounded-lg border px-2 py-1 text-[10.5px] font-medium transition ${
              appendMode
                ? "border-emerald-300 bg-emerald-500/15 text-emerald-800 hover:bg-emerald-500/25"
                : "border-slate-200/80 bg-white/70 text-slate-500 hover:bg-slate-100 hover:text-slate-700"
            }`}
          >
            <Layers2 className="h-3 w-3" />
            叠加{appendMode ? "中" : ""}
          </button>
          <button
            type="button"
            onClick={handleTogglePin}
            title={pinned ? "取消固定（点击外部自动收起）" : "固定窗口（Pin）"}
            className={`rounded-lg p-1.5 transition ${
              pinned
                ? "bg-amber-500/15 text-amber-700 hover:bg-amber-500/25"
                : "text-slate-400 hover:bg-slate-200/70 hover:text-slate-700"
            }`}
          >
            {pinned ? <Pin className="h-3.5 w-3.5" /> : <PinOff className="h-3.5 w-3.5" />}
          </button>
          <button
            type="button"
            onClick={handleClose}
            title="隐藏浮窗 (Esc)"
            className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-200/70 hover:text-slate-700"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </header>

      {/* Main Scrollable Content */}
      <main className="companion-scroll flex-1 space-y-2.5 overflow-y-auto px-3.5 py-3">
        {!selection ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 py-8 text-center">
            <div className="rounded-full bg-amber-100 p-3 text-amber-600">
              <BookOpen className="h-5 w-5" />
            </div>
            <div className="space-y-1.5">
              <p className="text-sm font-medium text-slate-700">
                <kbd className="rounded border border-slate-300 bg-slate-100 px-1.5 py-0.5 text-xs">
                  Alt
                </kbd>{" "}
                + 左键点击取整段 · 拖拽精准划词
              </p>
              <p className="text-xs text-slate-400">
                Alt+Shift+点多段/跨页叠加 · 跨栏断句自动续接 · 本地 OCR 零入侵
              </p>
            </div>
            <button
              type="button"
              onClick={handleDemo}
              className="rounded-lg bg-slate-900 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-slate-700"
            >
              加载双栏演示段落
            </button>
          </div>
        ) : selection.status === "matched" ? (
          <>
            {selection.message && (
              <div className="rounded-lg bg-blue-50/80 px-2.5 py-1.5 text-[11px] text-blue-700">
                {selection.message}
              </div>
            )}

            <QuoteHeader
              selection={selection}
              onAdjustLines={handleAdjustLines}
              onRemoveBlock={handleRemoveBlock}
              onClearStackedBlocks={handleClearStackedBlocks}
              onSetFocusSpan={handleSetFocusSpan}
              onToggleAutoStitch={handleToggleAutoStitch}
              onTextEdited={setEditedText}
            />

            {/* Four-layer context status bar (prepared for Phase 2 AI Q&A) */}
            <div className="rounded-xl border border-slate-200/80 bg-slate-50/80 px-3 py-2 text-[11px] text-slate-500">
              <div className="flex items-center justify-between gap-2">
                <span className="inline-flex items-center gap-1.5 font-medium text-slate-600">
                  <Layers className="h-3.5 w-3.5 text-teal-600" />
                  {isSpanMode
                    ? `四层上下文 · 词句 ${editedText.length} → 段落 ${blockContextLen} → 整页 ${selection.page_context_chars} 字 · 近页 ${selection.recent_pages_count}`
                    : `整页上下文 ${selection.page_context_chars} 字 · 近页缓存 ${selection.recent_pages_count} 页`}
                </span>
                {selection.page_context_preview && (
                  <button
                    type="button"
                    onClick={() => setShowContextPreview((v) => !v)}
                    className="shrink-0 text-blue-600 hover:underline"
                  >
                    {showContextPreview ? "收起预览" : "页内上下文"}
                  </button>
                )}
              </div>
              {showContextPreview && selection.page_context_preview && (
                <p className="mt-1.5 border-t border-slate-200/70 pt-1.5 leading-relaxed text-slate-500 select-text">
                  {selection.page_context_preview}
                </p>
              )}
            </div>

            {/* Phase 2 Reserved AI Q&A Zone */}
            <section className="rounded-xl border border-dashed border-slate-200 bg-slate-50/40 p-3">
              <div className="mb-2 flex items-center justify-between">
                <span className="inline-flex items-center gap-1.5 text-[11.5px] font-medium text-slate-600">
                  <Sparkles className="h-3.5 w-3.5 text-blue-500" />
                  AI 陪读问答区
                </span>
                <span className="rounded-full bg-slate-200/70 px-2 py-0.5 text-[10px] text-slate-500">
                  Phase 2 接入后端 SSE
                </span>
              </div>
              <div className="mb-2.5 flex flex-wrap gap-1.5">
                {PHASE2_QUICK_CHIPS.map((chip) => (
                  <button
                    key={chip}
                    type="button"
                    onClick={() => setDraftQuestion(chip)}
                    className="rounded-full border border-slate-200 bg-white px-2.5 py-1 text-[11px] text-slate-600 transition hover:border-blue-300 hover:bg-blue-50/50 hover:text-blue-700"
                  >
                    {chip}
                  </button>
                ))}
              </div>
              <div className="flex items-center gap-1.5">
                <input
                  type="text"
                  value={draftQuestion}
                  onChange={(e) => setDraftQuestion(e.target.value)}
                  placeholder={questionPlaceholder}
                  className="flex-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs text-slate-700 placeholder:text-slate-400 focus:border-blue-400 focus:outline-none"
                />
                <button
                  type="button"
                  disabled
                  title="Phase 2 将接入自定义 AI 后端 SSE 流式问答"
                  className="inline-flex items-center gap-1 rounded-lg bg-slate-200 px-2.5 py-1.5 text-xs font-medium text-slate-400 cursor-not-allowed"
                >
                  <Send className="h-3.5 w-3.5" />
                </button>
              </div>
            </section>
          </>
        ) : (
          <div className="rounded-xl border border-amber-200 bg-amber-50/80 p-3.5 text-xs text-amber-900">
            <div className="mb-1.5 flex items-center gap-1.5 font-semibold">
              <AlertTriangle className="h-4 w-4 text-amber-600" />
              {selection.status === "no_text_hit" ? "未命中正文段落" : "取段过程出现异常"}
            </div>
            <p className="leading-relaxed text-amber-800/90">
              {selection.message ?? "请确认按住 Alt 并直接左键点击或拖拽在正文文字区域。"}
            </p>
            {selection.possibly_elevated && (
              <p className="mt-2 rounded-lg bg-amber-100/80 px-2.5 py-1.5 text-[11px] text-amber-900">
                提示：目标窗口可能以管理员权限运行（UIPI 隔离），如需稳定拦截请以管理员身份运行本工具。
              </p>
            )}
          </div>
        )}
      </main>

      {/* Footer Status Bar */}
      <footer className="flex shrink-0 items-center justify-between border-t border-slate-100 bg-slate-50/80 px-3.5 py-1.5 text-[10.5px] text-slate-400">
        <span>OCR：{selection?.ocr_engine ?? "Windows.Media.Ocr"}</span>
        <span>Alt+点 整段 · Alt+拖 划词 · Alt+Shift+点 叠加</span>
      </footer>
    </div>
  );
}
