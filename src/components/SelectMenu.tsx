import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, Search } from "lucide-react";

export interface SelectOption {
  value: string;
  label: string;
}

interface SelectMenuProps {
  value: string;
  options: SelectOption[];
  ariaLabel: string;
  onChange: (value: string) => void;
  disabled?: boolean;
  compact?: boolean;
  searchable?: boolean;
  searchPlaceholder?: string;
}

interface MenuPosition {
  top?: number;
  bottom?: number;
  left: number;
  width: number;
  maxHeight: number;
  openUp: boolean;
}

export function SelectMenu({
  value,
  options,
  ariaLabel,
  onChange,
  disabled = false,
  compact = false,
  searchable = false,
  searchPlaceholder = "搜索选项...",
}: SelectMenuProps) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [pos, setPos] = useState<MenuPosition | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  const showSearch = searchable && options.length > 8;
  const filteredOptions = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!showSearch || !q) return options;
    return options.filter(
      (o) =>
        o.label.toLowerCase().includes(q) || o.value.toLowerCase().includes(q)
    );
  }, [options, query, showSearch]);

  useEffect(() => {
    if (!open) {
      setQuery("");
      return;
    }
    if (showSearch) {
      const timer = window.setTimeout(() => searchRef.current?.focus(), 20);
      return () => window.clearTimeout(timer);
    }
  }, [open, showSearch]);

  const updatePosition = useCallback(() => {
    const btn = triggerRef.current;
    if (!btn) return;
    const rect = btn.getBoundingClientRect();
    const gap = 5;
    const desiredMax = showSearch ? 320 : 248;
    const openUpThreshold = showSearch ? 200 : 160;
    const spaceBelow = window.innerHeight - rect.bottom - gap - 12;
    const spaceAbove = rect.top - gap - 12;
    const openUp = spaceBelow < openUpThreshold && spaceAbove > spaceBelow;
    const maxHeight = Math.max(120, Math.min(desiredMax, openUp ? spaceAbove : spaceBelow));
    const minBoxWidth = Math.max(rect.width, showSearch ? 236 : 160);
    const left = Math.max(8, Math.min(rect.left, window.innerWidth - minBoxWidth - 8));
    const next: MenuPosition = {
      top: openUp ? undefined : rect.bottom + gap,
      bottom: openUp ? window.innerHeight - rect.top + gap : undefined,
      left,
      width: Math.max(rect.width, showSearch ? 236 : 140),
      maxHeight,
      openUp,
    };

    setPos((prev) =>
      prev &&
      prev.top === next.top &&
      prev.bottom === next.bottom &&
      prev.left === next.left &&
      prev.width === next.width &&
      prev.maxHeight === next.maxHeight &&
      prev.openUp === next.openUp
        ? prev
        : next
    );
  }, [showSearch]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
  }, [open, updatePosition, options.length]);

  useEffect(() => {
    if (!open) return;
    const onDocDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (triggerRef.current?.contains(target)) return;
      if (menuRef.current?.contains(target)) return;
      e.stopPropagation();
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    const onScroll = (e: Event) => {
      if (menuRef.current && e.target instanceof Node && menuRef.current.contains(e.target)) {
        return;
      }
      updatePosition();
    };
    const onResize = () => updatePosition();

    document.addEventListener("mousedown", onDocDown, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", onResize);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      document.removeEventListener("mousedown", onDocDown, true);
      document.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", onResize);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [open, updatePosition]);

  const current = options.find((o) => o.value === value) || options[0];

  const menuEl =
    open && pos
      ? createPortal(
          <div
            ref={menuRef}
            className="dropdown-menu-portal"
            role="listbox"
            style={{
              position: "fixed",
              top: pos.top,
              bottom: pos.bottom,
              left: pos.left,
              minWidth: Math.min(pos.width, window.innerWidth - pos.left - 8),
              maxWidth: Math.min(380, window.innerWidth - pos.left - 8),
              maxHeight: pos.maxHeight,
              zIndex: 9999,
            }}
          >
            {showSearch && (
              <div className="dropdown-search-wrap">
                <Search size={13} className="dropdown-search-icon" />
                <input
                  ref={searchRef}
                  type="text"
                  className="dropdown-search-input"
                  aria-label={searchPlaceholder}
                  value={query}
                  placeholder={searchPlaceholder}
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={(e) => e.stopPropagation()}
                />
              </div>
            )}
            <div className="dropdown-items-scroll">
              {filteredOptions.length === 0 ? (
                <div className="dropdown-empty">无匹配选项</div>
              ) : (
                filteredOptions.map((opt) => {
                  const active = opt.value === value;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      role="option"
                      aria-selected={active}
                      className={`dropdown-item ${active ? "active" : ""}`}
                      onClick={() => {
                        onChange(opt.value);
                        setOpen(false);
                      }}
                    >
                      <span className="dropdown-item-text" title={opt.label}>
                        {opt.label}
                      </span>
                      {active && <Check size={14} style={{ flexShrink: 0 }} />}
                    </button>
                  );
                })
              )}
            </div>
          </div>,
          document.body
        )
      : null;

  return (
    <div className="dropdown">
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        className={`dropdown-trigger ${compact ? "compact" : ""} ${open ? "open" : ""}`}
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        onClick={() => !disabled && setOpen((v) => !v)}
      >
        <span className="dropdown-value">{current?.label ?? "—"}</span>
        <ChevronDown size={14} className="dropdown-chevron" />
      </button>
      {menuEl}
    </div>
  );
}
