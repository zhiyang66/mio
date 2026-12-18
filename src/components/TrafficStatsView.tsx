import {
  ArrowDown,
  ArrowLeftRight,
  ArrowUp,
  ChartColumn,
  CalendarDays,
  ChartPie,
  Globe,
  Info,
  LayoutGrid,
  MonitorSmartphone,
  Network,
  Trash2,
} from "lucide-react";
import s from "./TrafficStatsView.module.css";
import { useEffect, useState } from "react";
import type { SystemAppProcess, TrafficStatsSnapshot } from "../types";
import { api } from "../lib/api";
import { formatBytes } from "../lib/format";
import { splitNodePrefix } from "../lib/proxyNodes";
import { RankIdentity } from "./AppIdentity";
import { SlidingTabs } from "./SlidingTabs";

const periods = ["今日", "昨日", "近 7 天", "本月", "近 30 天", "自定义"];
const ymd = (d: Date) =>
  [
    d.getFullYear(),
    String(d.getMonth() + 1).padStart(2, "0"),
    String(d.getDate()).padStart(2, "0"),
  ].join("-");
function offset(date: string, n: number) {
  const day = new Date(date + "T12:00:00");
  day.setDate(day.getDate() + n);
  return ymd(day);
}
export function statsRange(period: string, today: string, start: string, end: string) {
  const last = period === "昨日" ? offset(today, -1) : period === "自定义" ? end : today;
  const first =
    period === "本月"
      ? today.slice(0, 8) + "01"
      : period === "自定义"
        ? start
        : offset(last, period === "近 30 天" ? -29 : period === "近 7 天" ? -6 : 0);
  const days = (Date.parse(last) - Date.parse(first)) / 86400000 + 1;
  return {
    first,
    last,
    days,
    valid: days >= 1 && days <= 90 && last <= today && first >= offset(today, -89),
  };
}

function formatNodeRankLabel(raw: string): string {
  if (raw === "COMPATIBLE") return "兼容占位";
  if (raw === "DIRECT") return "直连";
  if (raw === "REJECT" || raw === "REJECT-DROP") return "拦截";
  return splitNodePrefix(raw).label || raw;
}

export function TrafficStatsView({
  apps,
  devices,
  router,
  windowVisible = true,
  onToast,
}: {
  apps: SystemAppProcess[];
  devices?: Record<string, string>;
  router: boolean;
  windowVisible?: boolean;
  onToast?: (msg: string, isErr?: boolean) => void;
}) {
  const [period, setPeriod] = useState(periods[0]);
  const [today, setToday] = useState(() => ymd(new Date()));
  const [start, setStart] = useState(today);
  const [end, setEnd] = useState(today);
  const [selected, setSelected] = useState("");
  const [data, setData] = useState<TrafficStatsSnapshot>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [confirm, setConfirm] = useState(false);
  const [version, setVersion] = useState(0);
  const { first, last, days, valid } = statsRange(period, today, start, end);

  useEffect(() => {
    let active = true;
    let timer = 0;
    setSelected("");
    setConfirm(false);
    setError("");
    if (!valid || !windowVisible) return;

    async function update() {
      if (!active || document.hidden || !windowVisible) return;
      setLoading(true);
      try {
        const stats = await api.getTrafficStats(days, last);
        if (active) {
          setError("");
          setData(stats);
        }
      } catch (err) {
        if (active) setError(String(err).replace(/^Error:\s*/i, ""));
      } finally {
        if (active) setLoading(false);
      }
      if (active) {
        timer = window.setTimeout(() => {
          const nextToday = ymd(new Date());
          if (nextToday !== today) {
            setToday(nextToday);
            return;
          }
          void update();
        }, router ? 30000 : 10000);
      }
    }

    const onVisChange = () => {
      if (!document.hidden && windowVisible && active) {
        window.clearTimeout(timer);
        void update();
      }
    };
    document.addEventListener("visibilitychange", onVisChange);
    void update();
    return () => {
      active = false;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisChange);
    };
  }, [valid, days, last, today, version, router, windowVisible]);

  useEffect(() => {
    if (!confirm) return;
    const timer = window.setTimeout(() => setConfirm(false), 3000);
    return () => window.clearTimeout(timer);
  }, [confirm]);

  const total = data ? data.totalDownload + data.totalUpload : 0;
  const direct = data?.directBytes ?? 0;
  const proxy = data?.proxyBytes ?? 0;
  const classified = direct + proxy > 0;
  const splitDenom = Math.max(1, total, direct + proxy);
  const unknownBytes = Math.max(0, total - direct - proxy);
  const slices = [
    { name: "代理", value: proxy, color: "var(--primary)" },
    { name: "直连", value: direct, color: "var(--success)" },
    { name: "未归类", value: unknownBytes, color: "var(--surface-highest)" },
  ];
  const single = days === 1;
  const byHour = new Map(data?.hourly?.map((h) => [h.date, h]));
  const points = single
    ? Array.from({ length: 24 }, (_, i) => byHour.get(String(i).padStart(2, "0") + ":00"))
    : (data?.daily ?? []);
  const picked = points.find((b) => b?.date === selected);
  const maximum = Math.max(0, ...points.map((b) => (b ? b.upload + b.download : 0)));
  const scale = Math.max(4, Math.ceil(maximum / 4) * 4);
  const connText = (data?.totalConnections ?? 0).toLocaleString();
  const connFontSize = connText.length >= 9 ? 13 : connText.length >= 7 ? 15 : 17;
  const ranks = [
    {
      title: router ? "设备排行" : "应用排行",
      Icon: router ? MonitorSmartphone : LayoutGrid,
      items: data?.topApps ?? [],
    },
    { title: "域名排行", Icon: Globe, items: data?.topDomains ?? [] },
    { title: "节点排行", Icon: Network, items: data?.topNodes ?? [] },
  ];

  return (
    <>
      <section className="card card-pad">
        <div className={s.tools}>
          <SlidingTabs
            activeKey={period}
            className="seg-tabs"
            style={{ maxWidth: "100%", flexWrap: "wrap" }}
          >
            {periods.map((p) => (
              <button
                type="button"
                key={p}
                className={"seg-btn compact " + (period === p ? "active-white" : "")}
                aria-pressed={period === p}
                onClick={() => setPeriod(p)}
              >
                {p}
              </button>
            ))}
          </SlidingTabs>
          <div className={s.period}>
            {period === "自定义" ? (
              <>
                <input
                  aria-label="开始日期"
                  className="input mono"
                  type="date"
                  min={offset(today, -89)}
                  max={today}
                  value={start}
                  onChange={(e) => setStart(e.target.value)}
                />
                <span>至</span>
                <input
                  aria-label="结束日期"
                  className="input mono"
                  type="date"
                  min={start}
                  max={today}
                  value={end}
                  onChange={(e) => setEnd(e.target.value)}
                />
              </>
            ) : (
              <>
                <CalendarDays size={14} />
                <span className="mono">{first === last ? first : first + " 至 " + last}</span>
              </>
            )}
          </div>
          <button
            type="button"
            className={confirm ? "btn btn-danger btn-sm" : "btn btn-ghost btn-icon btn-sm"}
            title="清空全部历史统计"
            aria-label="清空全部历史统计"
            onClick={async () => {
              if (!confirm) {
                setConfirm(true);
                return;
              }
              try {
                await api.clearTrafficStats();
                setVersion((v) => v + 1);
                onToast?.("已清空历史流量统计");
              } catch (e) {
                const msg = String(e).replace(/^Error:\s*/i, "");
                setError(msg);
                onToast?.(msg, true);
              }
              setConfirm(false);
            }}
          >
            <Trash2 size={14} />
            {confirm && <span>确认清空</span>}
          </button>
        </div>
        {(!valid || error) && (
          <div role="alert" className="form-error-banner" style={{ marginTop: 12 }}>
            {error || "请选择近 90 天内的有效日期"}
          </div>
        )}
        {data && (
          <div className={s.metrics} style={{ opacity: loading ? 0.72 : 1, transition: "opacity 160ms ease" }}>
            {[
              { name: "总流量", value: total, color: "var(--text)", Icon: ArrowLeftRight },
              { name: "下载", value: data.totalDownload, color: "var(--download)", Icon: ArrowDown },
              { name: "上传", value: data.totalUpload, color: "var(--upload)", Icon: ArrowUp },
            ].map(({ name, value, color, Icon }) => {
              const [number, unit] = formatBytes(value).split(" ");
              return (
                <div key={name} className={s.metric}>
                  <div className={s.metricLabel}>
                    <Icon color={color} size={15} />
                    <span>{name}</span>
                  </div>
                  <div className={`${s.value} mono`} style={{ color }}>
                    {number} <small>{unit}</small>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>
      {data && (
        <>
          <section className={s.charts} aria-label="流量趋势与分流占比">
            <div className="card card-pad">
              <div className="section-head-row">
                <h2 className={s.rankTitle}>
                  <ChartColumn size={16} />
                  <span>流量趋势</span>
                </h2>
                <div className={s.legend} aria-live="polite">
                  {picked && <span className="mono">{picked.date}</span>}
                  <span>
                    <i className={s.dot} style={{ background: "var(--download)" }} />
                    下载 <span className="mono">{picked ? formatBytes(picked.download) : ""}</span>
                  </span>
                  <span>
                    <i className={s.dot} style={{ background: "var(--upload)" }} />
                    上传 <span className="mono">{picked ? formatBytes(picked.upload) : ""}</span>
                  </span>
                </div>
              </div>
              {!maximum ? (
                <div className={s.empty} style={{ minHeight: 171 }}>
                  <ChartColumn size={26} />
                  <span>{total && single ? "仅有当日汇总，暂无小时记录" : "这段时间暂无流量记录"}</span>
                </div>
              ) : (
                <div className={`${s.trend} mono`}>
                  {[0, 1, 2, 3, 4].map((i) => (
                    <div key={i} className={s.line} style={{ bottom: i * 25 + "%" }}>
                      <span>{i ? formatBytes((scale * i) / 4) : "0"}</span>
                    </div>
                  ))}
                  <div className={s.bars}>
                    {points.map((b, i) => {
                      const sum = b ? b.upload + b.download : 0;
                      const date = single ? String(i).padStart(2, "0") + ":00" : (b?.date ?? "");
                      const axis = single ? date.slice(0, 2) + "时" : date.slice(5);
                      return (
                        <button
                          type="button"
                          key={date}
                          className={s.slot}
                          disabled={!sum}
                          title={
                            b && sum
                              ? date + " ↓ " + formatBytes(b.download) + " ↑ " + formatBytes(b.upload)
                              : date + " 无记录"
                          }
                          aria-pressed={selected === date}
                          onClick={() => setSelected(selected === date ? "" : date)}
                        >
                          {b && sum > 0 && (
                            <span
                              className={s.bar}
                              style={{ height: Math.max(2, (sum / scale) * 100) + "%" }}
                            >
                              <span style={{ background: "var(--upload)", flex: b.upload }} />
                              <span style={{ background: "var(--download)", flex: b.download }} />
                            </span>
                          )}
                          {i % Math.ceil(points.length / 6) === 0 && (
                            <span className={s.label}>{axis}</span>
                          )}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
            <div className="card card-pad">
              <h2 className={s.rankTitle}>
                <ChartPie size={16} />
                <span>分流占比</span>
              </h2>
              <div className={s.breakdown}>
                <svg viewBox="0 0 120 120" className={s.ring} aria-hidden="true">
                  <circle
                    cx="60"
                    cy="60"
                    r="50"
                    fill="none"
                    stroke="var(--surface-container)"
                    strokeWidth="13"
                  />
                  {classified &&
                    slices.map(
                      ({ name, value, color }, i) =>
                        value > 0 && (
                          <circle
                            key={name}
                            cx="60"
                            cy="60"
                            r="50"
                            pathLength="100"
                            stroke={color}
                            strokeWidth="13"
                            fill="none"
                            strokeDasharray={(value * 100) / splitDenom + " 100"}
                            strokeDashoffset={
                              (-slices.slice(0, i).reduce((a, b) => a + b.value, 0) * 100) /
                              splitDenom
                            }
                          />
                        ),
                    )}
                  <g transform="rotate(90 60 60)" fill="var(--text)" textAnchor="middle">
                    <text
                      x="60"
                      y="60"
                      fontSize={connFontSize}
                      fontWeight="600"
                      style={{ fontFamily: "var(--font-mono)" }}
                    >
                      {connText}
                    </text>
                    <text x="60" y="77" fontSize="11" fill="var(--text-muted)">
                      连接数
                    </text>
                  </g>
                </svg>
                <div className={s.keyList}>
                  {slices.map(({ name, color, value }) => (
                    <div
                      key={name}
                      className={s.key}
                      title={classified ? formatBytes(value) : undefined}
                    >
                      <i className={s.dot} style={{ background: color }} />
                      <span>{name}</span>
                      <strong className="mono">
                        {classified ? ((100 * value) / splitDenom).toFixed(1) + "%" : "—"}
                      </strong>
                    </div>
                  ))}
                  {!classified && <span className={s.note}>暂无分流记录</span>}
                </div>
              </div>
            </div>
          </section>
          <section className={s.ranks} aria-label="流量排行">
            {ranks.map(({ title, Icon, items }, i) => (
              <div key={title} className="card card-pad">
                <h2 className={s.rankTitle}>
                  <Icon size={16} />
                  <span>{title}</span>
                </h2>
                {!items.length ? (
                  <div className={s.empty}>
                    <Icon size={23} />
                    <span>暂无{title.slice(0, 2)}记录</span>
                  </div>
                ) : (
                  <div className={s.list}>
                    {items.map((item) => (
                      <div className="stats-rank-row" key={item.name} title={item.name}>
                        <div className="stats-rank-meta">
                          <span className="stats-rank-name">
                            {i === 0 ? (
                              <RankIdentity
                                apps={apps}
                                router={router}
                                name={item.name}
                                devices={devices}
                              />
                            ) : i === 2 ? (
                              formatNodeRankLabel(item.name)
                            ) : (
                              item.name
                            )}
                          </span>
                          <span className="mono" style={{ color: "var(--text-sub)", flexShrink: 0 }}>
                            {formatBytes(item.upload + item.download)}
                          </span>
                        </div>
                        <div className="stats-rank-track">
                          <div
                            className="stats-rank-fill"
                            style={{
                              width:
                                Math.max(
                                  4,
                                  (100 * (item.upload + item.download)) /
                                    Math.max(1, items[0].upload + items[0].download)
                                ) + "%",
                            }}
                          />
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </section>
          <div className={s.note}>
            <Info size={14} />
            <span>仅统计内核可见流量，保留 90 天。短连接可能无法归类，域名只保留汇总。</span>
            {data.partialHistory && <span>旧记录缺少小时、域名或分流数据。</span>}
            {router && (
              <span>路由器按设备汇总，限制排行数量，每 10 分钟写入，断电可能丢失最近记录。</span>
            )}
          </div>
        </>
      )}
    </>
  );
}
