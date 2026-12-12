import React from "react";

interface MarkdownViewProps {
  content: string;
  onOpenExternal?: (url: string) => void;
}

function renderInline(
  text: string,
  onOpenExternal?: (url: string) => void
): React.ReactNode[] {
  const nodes: React.ReactNode[] = [];
  // Matches: `code` | **bold** | ~~strike~~ | [label](https://...)
  const tokenRe =
    /`([^`]+)`|\*\*([^*]+)\*\*|~~([^~]+)~~|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  let key = 0;

  while ((match = tokenRe.exec(text)) !== null) {
    if (match.index > lastIndex) {
      nodes.push(text.slice(lastIndex, match.index));
    }
    if (match[1] !== undefined) {
      nodes.push(
        <code key={key++} className="md-code mono">
          {match[1]}
        </code>
      );
    } else if (match[2] !== undefined) {
      nodes.push(
        <strong key={key++} className="md-strong">
          {renderInline(match[2], onOpenExternal)}
        </strong>
      );
    } else if (match[3] !== undefined) {
      nodes.push(<del key={key++}>{match[3]}</del>);
    } else if (match[4] !== undefined && match[5] !== undefined) {
      const url = match[5];
      nodes.push(
        <button
          key={key++}
          type="button"
          className="text-link md-link"
          title={url}
          onClick={() => onOpenExternal?.(url)}
        >
          {match[4]}
        </button>
      );
    }
    lastIndex = match.index + match[0].length;
  }

  if (lastIndex < text.length) {
    nodes.push(text.slice(lastIndex));
  }
  return nodes;
}

interface ListItemNode {
  indent: number;
  text: string;
  children: ListItemNode[];
}

export function MarkdownView({ content, onOpenExternal }: MarkdownViewProps) {
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  const blocks: React.ReactNode[] = [];
  let i = 0;
  let bkey = 0;

  while (i < lines.length) {
    const raw = lines[i];
    const trimmed = raw.trim();

    if (!trimmed) {
      i += 1;
      continue;
    }

    // Fenced code block ```
    if (trimmed.startsWith("```")) {
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length && !lines[i].trim().startsWith("```")) {
        codeLines.push(lines[i]);
        i += 1;
      }
      if (i < lines.length) i += 1;
      blocks.push(
        <pre key={bkey++} className="md-code-block mono">
          {codeLines.join("\n")}
        </pre>
      );
      continue;
    }

    // Horizontal rule --- or ***
    if (/^(?:-{3,}|\*{3,}|_{3,})$/.test(trimmed)) {
      blocks.push(<hr key={bkey++} className="md-hr" />);
      i += 1;
      continue;
    }

    // Headings # .. ####
    const headingMatch = trimmed.match(/^(#{1,4})\s+(.+)$/);
    if (headingMatch) {
      const level = headingMatch[1].length;
      const cls = level <= 2 ? "md-h2" : "md-h3";
      blocks.push(
        <div key={bkey++} className={cls}>
          {renderInline(headingMatch[2].trim(), onOpenExternal)}
        </div>
      );
      i += 1;
      continue;
    }

    // Blockquote > ...
    if (trimmed.startsWith(">")) {
      const quoteLines: string[] = [];
      while (i < lines.length && lines[i].trim().startsWith(">")) {
        quoteLines.push(lines[i].trim().replace(/^>\s?/, ""));
        i += 1;
      }
      blocks.push(
        <blockquote key={bkey++} className="md-quote">
          {quoteLines.map((ql, idx) => (
            <div key={idx}>{renderInline(ql, onOpenExternal)}</div>
          ))}
        </blockquote>
      );
      continue;
    }

    // Unordered list (supports 2+ space nested bullets)
    if (/^\s*[-*+]\s+/.test(raw)) {
      const roots: ListItemNode[] = [];
      const stack: ListItemNode[] = [];
      while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
        const m = lines[i].match(/^(\s*)[-*+]\s+(.*)$/);
        if (!m) break;
        const indent = m[1].replace(/\t/g, "  ").length;
        const node: ListItemNode = { indent, text: m[2].trim(), children: [] };
        while (stack.length > 0 && stack[stack.length - 1].indent >= indent) {
          stack.pop();
        }
        if (stack.length === 0) {
          roots.push(node);
        } else {
          stack[stack.length - 1].children.push(node);
        }
        stack.push(node);
        i += 1;
      }

      const renderItems = (items: ListItemNode[], nested = false): React.ReactNode => (
        <ul className={`md-list ${nested ? "nested" : ""}`}>
          {items.map((item, idx) => (
            <li key={idx} className="md-li">
              <span>{renderInline(item.text, onOpenExternal)}</span>
              {item.children.length > 0 && renderItems(item.children, true)}
            </li>
          ))}
        </ul>
      );

      blocks.push(<React.Fragment key={bkey++}>{renderItems(roots)}</React.Fragment>);
      continue;
    }

    // Ordered list 1. ...
    if (/^\s*\d+\.\s+/.test(raw)) {
      const items: string[] = [];
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        const m = lines[i].match(/^\s*\d+\.\s+(.*)$/);
        if (!m) break;
        items.push(m[1].trim());
        i += 1;
      }
      blocks.push(
        <ol key={bkey++} className="md-list ordered">
          {items.map((txt, idx) => (
            <li key={idx} className="md-li">
              {renderInline(txt, onOpenExternal)}
            </li>
          ))}
        </ol>
      );
      continue;
    }

    // GFM Markdown table: header row + separator row (| --- | --- |)
    if (
      trimmed.startsWith("|") &&
      i + 1 < lines.length &&
      /^\|?[\s:|-]+\|[\s:|-]*$/.test(lines[i + 1].trim()) &&
      lines[i + 1].includes("-")
    ) {
      // Split table cells respecting inline `code` spans and escaped `\|`
      const splitCells = (row: string): string[] => {
        const cleaned = row.trim().replace(/^\|/, "").replace(/(?<!\\)\|$/, "");
        const cells: string[] = [];
        let cur = "";
        let inCode = false;
        for (let idx = 0; idx < cleaned.length; idx += 1) {
          const ch = cleaned[idx];
          if (ch === "\\" && idx + 1 < cleaned.length && cleaned[idx + 1] === "|") {
            cur += "|";
            idx += 1;
            continue;
          }
          if (ch === "`") {
            inCode = !inCode;
            cur += ch;
            continue;
          }
          if (ch === "|" && !inCode) {
            cells.push(cur.trim());
            cur = "";
            continue;
          }
          cur += ch;
        }
        cells.push(cur.trim());
        return cells;
      };
      const headers = splitCells(raw);
      i += 2;
      const bodyRows: string[][] = [];
      while (i < lines.length && lines[i].trim().startsWith("|")) {
        bodyRows.push(splitCells(lines[i]));
        i += 1;
      }
      blocks.push(
        <div key={bkey++} className="md-table-wrap">
          <table className="md-table">
            <thead>
              <tr>
                {headers.map((h, idx) => (
                  <th key={idx}>{renderInline(h, onOpenExternal)}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {bodyRows.map((cols, rIdx) => (
                <tr key={rIdx}>
                  {headers.map((_, cIdx) => (
                    <td key={cIdx}>{renderInline(cols[cIdx] ?? "", onOpenExternal)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
      continue;
    }

    // Paragraph (always consume at least the current line so stray `|` can never loop forever)
    const para: string[] = [];
    do {
      para.push(lines[i].trim());
      i += 1;
    } while (
      i < lines.length &&
      lines[i].trim() !== "" &&
      !/^(#{1,4}\s+|```|>|\||\s*[-*+]\s+|\s*\d+\.\s+|(?:-{3,}|\*{3,}|_{3,})$)/.test(lines[i].trim())
    );
    if (para.length > 0) {
      blocks.push(
        <p key={bkey++} className="md-p">
          {renderInline(para.join(" "), onOpenExternal)}
        </p>
      );
    }
  }

  return <div className="md-content">{blocks}</div>;
}
