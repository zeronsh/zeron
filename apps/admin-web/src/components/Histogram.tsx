import { createMemo, createSignal, For, Show } from "solid-js";
import { formatBucketLabel, formatExactCount } from "../format";
import type { TrendPoint } from "../types";

interface HistogramProps {
  trend: TrendPoint[];
  bucketMs: number;
  range: string;
}

export function Histogram(props: HistogramProps) {
  const [hoveredIdx, setHoveredIdx] = createSignal<number | null>(null);

  const normalized = createMemo(() => {
    const raw = props.trend;
    if (raw.length === 0) return [] as TrendPoint[];
    const step = Math.max(60_000, props.bucketMs || 86_400_000);
    const map = new Map<number, number>();
    let minB = Math.floor(raw[0]!.bucket / step) * step;
    let maxB = Math.floor(raw[raw.length - 1]!.bucket / step) * step;
    for (const pt of raw) {
      const aligned = Math.floor(pt.bucket / step) * step;
      map.set(aligned, (map.get(aligned) ?? 0) + pt.count);
      if (aligned < minB) minB = aligned;
      if (aligned > maxB) maxB = aligned;
    }

    const minBuckets =
      props.range === "24h"
        ? 24
        : props.range === "7d"
          ? 7
          : props.range === "30d"
            ? 30
            : props.range === "1h"
              ? 12
              : 7;
    const span = Math.round((maxB - minB) / step);
    if (span > 48) {
      return Array.from(map.entries())
        .sort((a, b) => a[0] - b[0])
        .slice(-48)
        .map(([bucket, count]) => ({ bucket, count }));
    }

    const startB = Math.min(minB, maxB - (minBuckets - 1) * step);
    const out: TrendPoint[] = [];
    for (let b = startB; b <= maxB; b += step) {
      out.push({ bucket: b, count: map.get(b) ?? 0 });
    }
    return out;
  });

  const maxCount = createMemo(() => {
    let m = 1;
    for (const p of normalized()) {
      if (p.count > m) m = p.count;
    }
    return m;
  });

  const hoveredPoint = createMemo(() => {
    const idx = hoveredIdx();
    if (idx === null) return null;
    return normalized()[idx] ?? null;
  });

  const totalCount = createMemo(() =>
    normalized().reduce((acc, p) => acc + p.count, 0),
  );

  const rangeText = () =>
    props.range === "all" ? "all time" : `last ${props.range}`;

  return (
    <div class="activity-chart">
      <div class="activity-chart-head">
        <span class="activity-chart-label">Activity</span>
        <span class="activity-chart-readout">
          <Show
            when={hoveredPoint()}
            fallback={
              <Show
                when={normalized().length > 0}
                fallback={`0 events · ${rangeText()}`}
              >
                {`${formatExactCount(totalCount())} ${totalCount() === 1 ? "event" : "events"} · ${rangeText()}`}
              </Show>
            }
          >
            {(pt) =>
              `${formatExactCount(pt().count)} · ${formatBucketLabel(pt().bucket, props.bucketMs)}`
            }
          </Show>
        </span>
      </div>

      <Show
        when={normalized().length > 0}
        fallback={
          <svg
            class="activity-svg activity-svg-idle"
            viewBox="0 0 400 36"
            preserveAspectRatio="none"
            role="img"
            aria-label="No error events recorded in selected window"
          >
            <line
              class="activity-baseline-dashed"
              vector-effect="non-scaling-stroke"
              x1="0"
              y1="34.5"
              x2="400"
              y2="34.5"
            />
          </svg>
        }
      >
        <svg
          class="activity-svg"
          viewBox="0 0 400 36"
          preserveAspectRatio="none"
          role="img"
          aria-label="Error event volume over time"
          onPointerLeave={() => setHoveredIdx(null)}
        >
          <line
            class="activity-baseline"
            vector-effect="non-scaling-stroke"
            x1="0"
            y1="35.5"
            x2="400"
            y2="35.5"
          />
          <For each={normalized()}>
            {(pt, idx) => {
              const barGeom = createMemo(() => {
                const len = Math.max(1, normalized().length);
                const slot = 400 / len;
                const gap = Math.min(3.5, Math.max(1.25, slot * 0.24));
                const w = Math.max(2, Math.min(24, slot - gap));
                const x = idx() * slot + (slot - w) / 2;
                const h = pt.count > 0 ? Math.max(2.5, (pt.count / maxCount()) * 32) : 0;
                const y = 35 - h;
                return { x, y, w, h, slot, slotX: idx() * slot };
              });

              return (
                <g onPointerEnter={() => setHoveredIdx(idx())}>
                  <rect
                    x={barGeom().slotX}
                    y={0}
                    width={barGeom().slot}
                    height={36}
                    fill="transparent"
                  />
                  <Show when={barGeom().h > 0}>
                    <rect
                      class={{
                        "activity-bar": true,
                        active: hoveredIdx() === idx(),
                      }}
                      x={barGeom().x}
                      y={barGeom().y}
                      width={barGeom().w}
                      height={barGeom().h}
                      rx="1"
                    />
                  </Show>
                </g>
              );
            }}
          </For>
        </svg>
      </Show>
    </div>
  );
}
