import { useEffect, useRef, useState } from "react";
import {
  ArrowDownToLine,
  ArrowUpToLine,
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  Crosshair,
  Link2,
  Pencil,
  RotateCcw,
  Trash2,
  Undo2,
  X,
} from "lucide-react";
import type { SelectedBlockSummary, SelectionPayload } from "../types/capture";

interface QuoteHeaderProps {
  selection: SelectionPayload;
  onAdjustLines: (deltaTop: number, deltaBottom: number) => void;
  onRemoveBlock: (blockId: number) => void;
  onClearStackedBlocks: () => void;
  onSetFocusSpan: (focusText: string | null) => void;
  onToggleAutoStitch: () => void;
  onTextEdited: (text: string) => void;
}

function columnLabel(column: SelectionPayload["column"], isDual: boolean): string {
  if (!isDual) return "单栏";
  if (column === "left") return "左栏";
  if (column === "right") return "右栏";
  return "双栏";
}

function blockChipLabel(block: SelectedBlockSummary, isDual: boolean): string {
  if (!block.on_current_page) return "跨页";
  if (block.is_auto_stitched) return "跨栏续接";
  return columnLabel(block.column, isDual);
}

/** Highlight `focusText` inside `blockContext` when rendering Span mode's Block Context card. */
function renderHighlightedContext(blockContext: string, focusText: string) {
  const needle = focusText.trim();
  if (!needle) {
    return blockContext;
  }

  const idx = blockContext.indexOf(needle);
  if (idx !== -1) {
    return (
      <>
        {blockContext.slice(0, idx)}
        <mark className="rounded bg-sky-200/85 px-0.5 font-medium text-sky-950">
          {blockContext.slice(idx, idx + needle.length)}
        </mark>
        {blockContext.slice(idx + needle.length)}
      </>
    );
  }

  // Fallback: match ignoring whitespace differences (e.g. newline/space across lines).
  const compactNeedle = needle.replace(/\s+/g, "");
  if (!compactNeedle) {
    return blockContext;
  }
  let compactSource = "";
  const indexMap: number[] = [];
  for (let i = 0; i < blockContext.length; i += 1) {
    if (!/\s/.test(blockContext[i])) {
      compactSource += blockContext[i];
      indexMap.push(i);
    }
  }
  const cIdx = compactSource.indexOf(compactNeedle);
  if (cIdx === -1) {
    return blockContext;
  }
  const origStart = indexMap[cIdx];
  const origEnd = indexMap[cIdx + compactNeedle.length - 1] + 1;
  return (
    <>
      {blockContext.slice(0, origStart)}
      <mark className="rounded bg-sky-200/85 px-0.5 font-medium text-sky-950">
        {blockContext.slice(origStart, origEnd)}
      </mark>
      {blockContext.slice(origEnd)}
    </>
  );
}

export function QuoteHeader({
  selection,
  onAdjustLines,
  onRemoveBlock,
  onClearStackedBlocks,
  onSetFocusSpan,
  onToggleAutoStitch,
  onTextEdited,
}: QuoteHeaderProps) {
  const isSpanMode = selection.selection_mode === "span" && Boolean(selection.focus_text);
  const blockContextText = selection.block_context || selection.paragraph_text;
  const primaryDisplayText = isSpanMode ? (selection.focus_text ?? "") : blockContextText;

  const [expanded, setExpanded] = useState(true);
  const [showBlockContext, setShowBlockContext] = useState(true);
  const [editing, setEditing] = useState(false);
  const [draftText, setDraftText] = useState(primaryDisplayText);
  const [copied, setCopied] = useState(false);
  const [inlineSelection, setInlineSelection] = useState<string>("");
  const paragraphRef = useRef<HTMLParagraphElement | null>(null);

  useEffect(() => {
    setDraftText(primaryDisplayText);
    setEditing(false);
    setExpanded(true);
    setInlineSelection("");
  }, [selection.id, primaryDisplayText]);

  const [startLine, endLine] = selection.line_range;
  const totalLines = selection.column_line_count;
  const hasCurrentPageBlock =
    selection.blocks.length === 0 || selection.blocks.some((b) => b.on_current_page);
  const canExpandTop = hasCurrentPageBlock && startLine > 0;
  const canExpandBottom = hasCurrentPageBlock && endLine + 1 < totalLines;
  const canShrink = hasCurrentPageBlock && endLine > startLine;
  const isLong = draftText.length > 110;

  const blocks = selection.blocks ?? [];
  const hasAutoStitched = blocks.some((b) => b.is_auto_stitched);
  const hasCrossPage = blocks.some((b) => !b.on_current_page);
  const showBlockChips = blocks.length > 1 || hasCrossPage || hasAutoStitched;

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(draftText);
      setCopied(true);
      setTimeout(() => setCopied(false), 1400);
    } catch {
      // Clipboard may be unavailable in restricted contexts
    }
  };

  const handleCommitEdit = () => {
    setEditing(false);
    onTextEdited(draftText);
  };

  const captureInlineSelection = () => {
    if (editing || isSpanMode) {
      setInlineSelection("");
      return;
    }
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || !paragraphRef.current) {
      setInlineSelection("");
      return;
    }
    const anchorInside = sel.anchorNode && paragraphRef.current.contains(sel.anchorNode);
    const focusInside = sel.focusNode && paragraphRef.current.contains(sel.focusNode);
    if (!anchorInside || !focusInside) {
      setInlineSelection("");
      return;
    }
    const picked = sel.toString().trim();
    setInlineSelection(picked);
  };

  const handleConfirmInlineFocus = () => {
    const picked = inlineSelection.trim();
    if (!picked) return;
    window.getSelection()?.removeAllRanges();
    setInlineSelection("");
    onSetFocusSpan(picked);
  };

  // --- Span Mode: Prominent Focus Target + Collapsible Block Context ---
  if (isSpanMode) {
    return (
      <div className="space-y-2">
        {/* Layer 1: Focused Word / Sentence Card */}
        <section className="rounded-xl border border-sky-200/90 bg-sky-50/75 p-3 shadow-xs">
          <div className="mb-1.5 flex items-center justify-between gap-2 text-[11px] text-slate-500">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="inline-flex items-center gap-1 rounded-md bg-sky-600/15 px-1.5 py-0.5 font-medium text-sky-800">
                <Crosshair className="h-3 w-3" />
                精准划词/选句
              </span>
              <span className="text-slate-500">{draftText.length} 字</span>
              {selection.cache_hit ? (
                <span className="rounded-md bg-emerald-500/15 px-1.5 py-0.5 font-medium text-emerald-700">
                  同页缓存 · {selection.capture_ms}ms
                </span>
              ) : (
                <span className="rounded-md bg-slate-200/70 px-1.5 py-0.5 text-slate-600">
                  {selection.capture_method} · {selection.capture_ms + selection.ocr_ms}ms
                </span>
              )}
            </div>

            <div className="flex items-center gap-1">
              <button
                type="button"
                onClick={handleCopy}
                title="复制聚焦词句"
                className="inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-slate-500 transition hover:bg-sky-200/60 hover:text-slate-800"
              >
                {copied ? (
                  <Check className="h-3.5 w-3.5 text-emerald-600" />
                ) : (
                  <Copy className="h-3.5 w-3.5" />
                )}
              </button>
              <button
                type="button"
                onClick={() => (editing ? handleCommitEdit() : setEditing(true))}
                title={editing ? "完成纠错" : "编辑聚焦词句"}
                className={`inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 transition ${
                  editing
                    ? "bg-sky-600 text-white"
                    : "text-slate-500 hover:bg-sky-200/60 hover:text-slate-800"
                }`}
              >
                <Pencil className="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                onClick={() => onSetFocusSpan(null)}
                title="取消划词聚焦，回到整段模式"
                className="inline-flex items-center gap-1 rounded-md border border-sky-300/80 bg-white/85 px-2 py-0.5 font-medium text-sky-700 transition hover:bg-sky-100"
              >
                <Undo2 className="h-3 w-3" />
                回到整段
              </button>
            </div>
          </div>

          {editing ? (
            <div className="space-y-1.5">
              <textarea
                value={draftText}
                onChange={(e) => setDraftText(e.target.value)}
                rows={3}
                className="w-full resize-none rounded-lg border border-sky-300 bg-white px-2.5 py-2 text-[13.5px] leading-relaxed text-slate-800 select-text focus:border-sky-500 focus:outline-none"
              />
              <div className="flex justify-end gap-1.5 text-[11px]">
                <button
                  type="button"
                  onClick={() => {
                    setDraftText(primaryDisplayText);
                    setEditing(false);
                  }}
                  className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-slate-500 hover:bg-slate-200/70"
                >
                  <RotateCcw className="h-3 w-3" />
                  还原
                </button>
                <button
                  type="button"
                  onClick={handleCommitEdit}
                  className="rounded-md bg-sky-600 px-2.5 py-1 font-medium text-white hover:bg-sky-700"
                >
                  保存纠错
                </button>
              </div>
            </div>
          ) : (
            <p className="max-h-32 overflow-y-auto pr-1 text-[14px] font-medium leading-[1.7] text-slate-900 select-text companion-scroll whitespace-pre-wrap">
              {draftText}
            </p>
          )}
        </section>

        {/* Layer 2: Auto-carried Surrounding Block Context */}
        <section className="rounded-xl border border-amber-200/80 bg-amber-50/55 px-3 py-2 text-[11.5px]">
          <div className="flex items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10.5px] font-medium text-amber-800">
                所属段落上下文
              </span>
              {hasAutoStitched && (
                <span className="inline-flex items-center gap-0.5 rounded bg-teal-500/15 px-1.5 py-0.5 text-[10.5px] font-medium text-teal-800">
                  <Link2 className="h-2.5 w-2.5" />
                  跨栏续接
                </span>
              )}
              <span className="text-[11px] text-slate-500">
                {blocks.length > 1 ? `共 ${blocks.length} 块 · ` : ""}
                {blockContextText.length} 字
              </span>
            </div>
            <button
              type="button"
              onClick={() => setShowBlockContext((v) => !v)}
              className="inline-flex items-center gap-0.5 text-[11px] text-amber-800 hover:underline"
            >
              {showBlockContext ? "收起段落" : "展开段落"}
              {showBlockContext ? (
                <ChevronUp className="h-3 w-3" />
              ) : (
                <ChevronDown className="h-3 w-3" />
              )}
            </button>
          </div>

          {showBlockContext && (
            <>
              <p className="mt-1.5 max-h-28 overflow-y-auto border-t border-amber-200/60 pt-1.5 pr-1 text-[12.5px] leading-[1.65] text-slate-700 select-text companion-scroll whitespace-pre-wrap">
                {renderHighlightedContext(blockContextText, draftText)}
              </p>

              <div className="mt-1.5 flex items-center justify-between border-t border-amber-200/50 pt-1.5 text-[10.5px]">
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    disabled={!canExpandTop}
                    onClick={() => onAdjustLines(-1, 0)}
                    className="inline-flex items-center gap-0.5 rounded border border-amber-200/90 bg-white/80 px-1.5 py-0.5 text-slate-600 transition hover:border-amber-400 hover:text-amber-900 disabled:cursor-not-allowed disabled:opacity-40"
                  >
                    <ArrowUpToLine className="h-2.5 w-2.5" />
                    上扩
                  </button>
                  <button
                    type="button"
                    disabled={!canExpandBottom}
                    onClick={() => onAdjustLines(0, 1)}
                    className="inline-flex items-center gap-0.5 rounded border border-amber-200/90 bg-white/80 px-1.5 py-0.5 text-slate-600 transition hover:border-amber-400 hover:text-amber-900 disabled:cursor-not-allowed disabled:opacity-40"
                  >
                    <ArrowDownToLine className="h-2.5 w-2.5" />
                    下扩
                  </button>
                  {canShrink && (
                    <button
                      type="button"
                      onClick={() => onAdjustLines(0, -1)}
                      className="rounded px-1.5 py-0.5 text-slate-400 transition hover:bg-amber-100 hover:text-slate-700"
                    >
                      收末行
                    </button>
                  )}
                </div>
                <span className="text-slate-400">提问时自动附带此段落上下文</span>
              </div>
            </>
          )}
        </section>
      </div>
    );
  }

  // --- Paragraph / Multi-block Stacking Mode ---
  return (
    <section className="rounded-xl border border-amber-200/80 bg-amber-50/70 p-3 shadow-xs">
      <div className="mb-1.5 flex items-center justify-between gap-2 text-[11px] text-slate-500">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="inline-flex items-center gap-1 rounded-md bg-amber-500/15 px-1.5 py-0.5 font-medium text-amber-800">
            {hasAutoStitched && blocks.length === 2 ? (
              <>
                <Link2 className="h-3 w-3" />
                跨栏续接
              </>
            ) : blocks.length > 1 ? (
              `已叠加 ${blocks.length} 块`
            ) : (
              columnLabel(selection.column, selection.is_dual_column)
            )}
          </span>
          {totalLines > 0 && (
            <span className="text-slate-500">
              第 {startLine + 1}–{endLine + 1} 行 / 共 {totalLines} 行
            </span>
          )}
          {selection.cache_hit ? (
            <span className="rounded-md bg-emerald-500/15 px-1.5 py-0.5 font-medium text-emerald-700">
              同页缓存 · {selection.capture_ms}ms
            </span>
          ) : (
            <span className="rounded-md bg-slate-200/70 px-1.5 py-0.5 text-slate-600">
              {selection.capture_method} · {selection.capture_ms + selection.ocr_ms}ms
            </span>
          )}
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={handleCopy}
            title="复制段落原文"
            className="inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-slate-500 transition hover:bg-amber-200/60 hover:text-slate-800"
          >
            {copied ? (
              <Check className="h-3.5 w-3.5 text-emerald-600" />
            ) : (
              <Copy className="h-3.5 w-3.5" />
            )}
          </button>
          <button
            type="button"
            onClick={() => (editing ? handleCommitEdit() : setEditing(true))}
            title={editing ? "完成纠错" : "编辑纠错"}
            className={`inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 transition ${
              editing
                ? "bg-amber-500 text-white"
                : "text-slate-500 hover:bg-amber-200/60 hover:text-slate-800"
            }`}
          >
            <Pencil className="h-3.5 w-3.5" />
          </button>
          {isLong && !editing && (
            <button
              type="button"
              onClick={() => setExpanded((v) => !v)}
              title={expanded ? "折叠段落" : "展开全文"}
              className="inline-flex items-center rounded-md px-1 py-0.5 text-slate-500 transition hover:bg-amber-200/60 hover:text-slate-800"
            >
              {expanded ? (
                <ChevronUp className="h-3.5 w-3.5" />
              ) : (
                <ChevronDown className="h-3.5 w-3.5" />
              )}
            </button>
          )}
        </div>
      </div>

      {/* Multi-block Stacked / Stitched Tag Bar */}
      {showBlockChips && (
        <div className="mb-2 flex flex-wrap items-center gap-1.5 rounded-lg border border-amber-200/70 bg-white/70 px-2 py-1.5 text-[10.5px]">
          {blocks.map((blk) => (
            <span
              key={blk.block_id}
              title={`第 ${blk.line_range[0] + 1}-${blk.line_range[1] + 1} 行 · ${blk.char_count} 字`}
              className={`inline-flex max-w-[175px] items-center gap-1 rounded-md border px-1.5 py-0.5 ${
                !blk.on_current_page
                  ? "border-slate-200 bg-slate-100/90 text-slate-600"
                  : blk.is_auto_stitched
                    ? "border-teal-200 bg-teal-50/90 text-teal-800"
                    : "border-amber-200 bg-amber-100/70 text-amber-900"
              }`}
            >
              <span className="shrink-0 font-semibold">
                {blockChipLabel(blk, selection.is_dual_column)}
              </span>
              <span className="truncate opacity-80">{blk.preview}</span>
              {blocks.length > 1 && (
                <button
                  type="button"
                  onClick={() => onRemoveBlock(blk.block_id)}
                  title="移除此块"
                  className="ml-0.5 shrink-0 rounded p-0.5 text-slate-400 transition hover:bg-slate-200/70 hover:text-slate-800"
                >
                  <X className="h-2.5 w-2.5" />
                </button>
              )}
            </span>
          ))}
          {blocks.length > 1 && (
            <button
              type="button"
              onClick={onClearStackedBlocks}
              title="清空叠加，仅保留最后一块"
              className="ml-auto inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-slate-400 transition hover:bg-amber-100 hover:text-amber-900"
            >
              <Trash2 className="h-3 w-3" />
              清空叠加
            </button>
          )}
        </div>
      )}

      {editing ? (
        <div className="space-y-1.5">
          <textarea
            value={draftText}
            onChange={(e) => setDraftText(e.target.value)}
            rows={4}
            className="w-full resize-none rounded-lg border border-amber-300 bg-white px-2.5 py-2 text-[13px] leading-relaxed text-slate-800 select-text focus:border-amber-500 focus:outline-none"
          />
          <div className="flex justify-end gap-1.5 text-[11px]">
            <button
              type="button"
              onClick={() => {
                setDraftText(primaryDisplayText);
                setEditing(false);
              }}
              className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-slate-500 hover:bg-slate-200/70"
            >
              <RotateCcw className="h-3 w-3" />
              还原
            </button>
            <button
              type="button"
              onClick={handleCommitEdit}
              className="rounded-md bg-amber-600 px-2.5 py-1 font-medium text-white hover:bg-amber-700"
            >
              保存纠错
            </button>
          </div>
        </div>
      ) : (
        <>
          <p
            ref={paragraphRef}
            onMouseUp={captureInlineSelection}
            onKeyUp={captureInlineSelection}
            className={`text-[13.5px] leading-[1.7] text-slate-800 select-text whitespace-pre-wrap ${
              expanded ? "max-h-40 overflow-y-auto companion-scroll pr-1" : "line-clamp-2"
            }`}
          >
            {draftText}
          </p>

          {/* Secondary Inline Span Focus Action Bar */}
          {inlineSelection.length > 0 && (
            <div className="mt-2 flex items-center justify-between gap-2 rounded-lg border border-sky-200 bg-sky-50/95 px-2.5 py-1.5 text-[11px]">
              <span className="truncate text-sky-800">
                已划选「{inlineSelection.slice(0, 18)}
                {inlineSelection.length > 18 ? "…" : ""}」
              </span>
              <div className="flex shrink-0 items-center gap-1">
                <button
                  type="button"
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={handleConfirmInlineFocus}
                  className="inline-flex items-center gap-1 rounded-md bg-sky-600 px-2 py-0.5 font-medium text-white transition hover:bg-sky-700"
                >
                  <Crosshair className="h-3 w-3" />
                  聚焦所选词句 ({inlineSelection.length}字)
                </button>
                <button
                  type="button"
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => {
                    window.getSelection()?.removeAllRanges();
                    setInlineSelection("");
                  }}
                  className="rounded-md px-1.5 py-0.5 text-slate-400 hover:bg-sky-100 hover:text-slate-700"
                >
                  取消
                </button>
              </div>
            </div>
          )}
        </>
      )}

      {/* Line-range fine-tuning & cross-column auto-stitch controls */}
      <div className="mt-2 flex flex-wrap items-center justify-between gap-1.5 border-t border-amber-200/60 pt-2 text-[11px]">
        <div className="flex items-center gap-1">
          <button
            type="button"
            disabled={!canExpandTop}
            onClick={() => onAdjustLines(-1, 0)}
            className="inline-flex items-center gap-1 rounded-md border border-amber-200/90 bg-white/80 px-2 py-0.5 text-slate-600 transition hover:border-amber-400 hover:text-amber-900 disabled:cursor-not-allowed disabled:opacity-40"
          >
            <ArrowUpToLine className="h-3 w-3" />
            上扩一行
          </button>
          <button
            type="button"
            disabled={!canExpandBottom}
            onClick={() => onAdjustLines(0, 1)}
            className="inline-flex items-center gap-1 rounded-md border border-amber-200/90 bg-white/80 px-2 py-0.5 text-slate-600 transition hover:border-amber-400 hover:text-amber-900 disabled:cursor-not-allowed disabled:opacity-40"
          >
            <ArrowDownToLine className="h-3 w-3" />
            下扩一行
          </button>
          {canShrink && (
            <button
              type="button"
              onClick={() => onAdjustLines(0, -1)}
              title="收缩末行"
              className="rounded-md px-1.5 py-0.5 text-slate-400 transition hover:bg-amber-100 hover:text-slate-700"
            >
              收末行
            </button>
          )}
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={onToggleAutoStitch}
            title="开启后双栏左末段断句会自动无缝续接右栏首段"
            className={`inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10.5px] transition ${
              selection.auto_stitch_cross_column
                ? "border-teal-300/80 bg-teal-50/90 text-teal-700 hover:bg-teal-100"
                : "border-slate-200 bg-white/70 text-slate-400 hover:text-slate-600"
            }`}
          >
            <Link2 className="h-2.5 w-2.5" />
            跨栏续接{selection.auto_stitch_cross_column ? "开" : "关"}
          </button>
          <span className="text-[10.5px] text-slate-400">{draftText.length} 字</span>
        </div>
      </div>
    </section>
  );
}
