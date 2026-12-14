import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { HelpCircle } from "lucide-react";

export interface HelpTipProps {
  title: string;
  summary: string;
  scenario?: string;
  recommend?: string;
  sectionLabel?: string;
  tags?: string[];
  note?: string;
  ariaLabel?: string;
}

interface PopoverPos {
  top?: number;
  bottom?: number;
  left: number;
  openUp: boolean;
}

export function HelpTip({
  title,
  summary,
  scenario,
  recommend,
  sectionLabel,
  tags,
  note,
  ariaLabel,
}: HelpTipProps) {
  const [pos, setPos] = useState<PopoverPos | null>(null);
  const btnRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!pos) return;
    const dismiss = () => setPos(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setPos(null);
    };
    window.addEventListener("scroll", dismiss, true);
    window.addEventListener("resize", dismiss);
    document.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("scroll", dismiss, true);
      window.removeEventListener("resize", dismiss);
      document.removeEventListener("keydown", onKey);
    };
  }, [Boolean(pos)]);

  const openTip = () => {
    const el = btnRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const width = 310;
    const estimatedHeight = tags && tags.length > 0 ? 245 : 235;
    const left = Math.max(
      12,
      Math.min(window.innerWidth - width - 12, rect.left + rect.width / 2 - width / 2)
    );
    const openUp =
      rect.bottom + estimatedHeight > window.innerHeight && rect.top > estimatedHeight;
    setPos({
      top: openUp ? undefined : rect.bottom + 8,
      bottom: openUp ? window.innerHeight - rect.top + 8 : undefined,
      left,
      openUp,
    });
  };

  const closeTip = () => setPos(null);

  return (
    <>
      <button
        ref={btnRef}
        type="button"
        className="group-help-trigger"
        aria-label={ariaLabel || `了解 ${title}`}
        onClick={(e) => {
          e.stopPropagation();
          if (pos) closeTip();
          else openTip();
        }}
        onMouseEnter={openTip}
        onMouseLeave={closeTip}
        onFocus={openTip}
        onBlur={closeTip}
      >
        <HelpCircle size={13.5} />
      </button>

      {pos &&
        createPortal(
          <div
            className="group-help-popover setting-help-popover"
            role="tooltip"
            style={{
              position: "fixed",
              top: pos.top,
              bottom: pos.bottom,
              left: pos.left,
            }}
          >
            <div className="group-help-title">{title}</div>
            <div className="group-help-desc">{summary}</div>
            {scenario && (
              <div className="setting-help-meta">
                <span className="setting-help-meta-label">适用场景：</span>
                <span>{scenario}</span>
              </div>
            )}
            {recommend && (
              <div className="setting-help-rec">
                <span className="badge badge-primary" style={{ fontSize: 10.5 }}>
                  推荐：{recommend}
                </span>
              </div>
            )}
            {sectionLabel && <div className="group-help-section">{sectionLabel}</div>}
            {tags && tags.length > 0 && (
              <div className="group-help-tags">
                {tags.map((tag) => (
                  <span key={tag} className="badge badge-primary">
                    {tag}
                  </span>
                ))}
              </div>
            )}
            {note && <div className="group-help-note">{note}</div>}
          </div>,
          document.body
        )}
    </>
  );
}
