import { useEffect, useState } from "react";
import {
  ArrowDownToLine,
  ArrowUpToLine,
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  Pencil,
  RotateCcw,
} from "lucide-react";
import type { SelectionPayload } from "../types/capture";

interface QuoteHeaderProps {
  selection: SelectionPayload;
  onAdjustLines: (deltaTop: number, deltaBottom: number) => void;
  onTextEdited: (text: string) => void;
}

function columnBadge(column: SelectionPayload["column"], isDual: boolean): string {
  if (!isDual) return "单栏";
  if (column === "left") return "左栏";
  if (column === "right") return "右栏";
  return "双栏";
}

export function QuoteHeader({ selection, onAdjustLines, onTextEdited }: QuoteHeaderProps) {
  const [expanded, setExpanded] = useState(true);
  const [editing, setEditing] = useState(false);
  const [draftText, setDraftText] = useState(selection.paragraph_text);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    setDraftText(selection.paragraph_text);
    setEditing(false);
    setExpanded(true);
  }, [selection.id, selection.paragraph_text]);

  const [startLine, endLine] = selection.line_range;
  const totalLines = selection.column_line_count;
  const canExpandTop = startLine > 0;
  const canExpandBottom = endLine + 1 < totalLines;
  const canShrink = endLine > startLine;
  const isLong = draftText.length > 110;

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

  return (
    <section className="rounded-xl border border-amber-200/80 bg-amber-50/70 p-3 shadow-xs">
      <div className="mb-1.5 flex items-center justify-between gap-2 text-[11px] text-slate-500">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="inline-flex items-center rounded-md bg-amber-500/15 px-1.5 py-0.5 font-medium text-amber-800">
            {columnBadge(selection.column, selection.is_dual_column)}
          </span>
          <span className="text-slate-500">
            第 {startLine + 1}–{endLine + 1} 行 / 共 {totalLines} 行
          </span>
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
            {copied ? <Check className="h-3.5 w-3.5 text-emerald-600" /> : <Copy className="h-3.5 w-3.5" />}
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
              {expanded ? <ChevronUp className="h-3.5 w-3.5" /> : <ChevronDown className="h-3.5 w-3.5" />}
            </button>
          )}
        </div>
      </div>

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
                setDraftText(selection.paragraph_text);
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
        <p
          className={`text-[13.5px] leading-[1.7] text-slate-800 select-text ${
            expanded ? "max-h-40 overflow-y-auto companion-scroll pr-1" : "line-clamp-2"
          }`}
        >
          {draftText}
        </p>
      )}

      {/* Line-range fine-tuning controls (↑ 扩一行 / ↓ 扩一行) */}
      <div className="mt-2 flex items-center justify-between border-t border-amber-200/60 pt-2 text-[11px]">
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
        <span className="text-[10.5px] text-slate-400">{draftText.length} 字</span>
      </div>
    </section>
  );
}
