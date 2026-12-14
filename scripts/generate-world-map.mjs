import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { feature } from "topojson-client";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(__dirname, "..");
const topoPath = path.join(rootDir, "node_modules/world-atlas/countries-110m.json");
const outPath = path.join(rootDir, "src/data/worldGlobeGeo.json");

// Quantize lon/lat to 0.1 degree integers (tenths of a degree) to keep bundle compact
// while preserving crisp Natural Earth 110m country coastlines on the 3D sphere.
function encodeRing(ring) {
  if (!ring || ring.length < 3) return null;
  const flat = [];
  let prevLon = null;
  let prevLat = null;
  for (let i = 0; i < ring.length; i += 1) {
    const lon10 = Math.round(ring[i][0] * 10);
    const lat10 = Math.round(ring[i][1] * 10);
    if (lon10 === prevLon && lat10 === prevLat) continue;
    flat.push(lon10, lat10);
    prevLon = lon10;
    prevLat = lat10;
  }
  // Drop closing duplicate if equal to first point
  if (
    flat.length >= 6 &&
    flat[0] === flat[flat.length - 2] &&
    flat[1] === flat[flat.length - 1]
  ) {
    flat.length -= 2;
  }
  return flat.length >= 6 ? flat : null;
}

function extractRings(geom) {
  if (!geom) return [];
  const rings = [];
  if (geom.type === "Polygon") {
    const encoded = encodeRing(geom.coordinates[0]);
    if (encoded) rings.push(encoded);
  } else if (geom.type === "MultiPolygon") {
    for (const poly of geom.coordinates) {
      const encoded = encodeRing(poly[0]);
      if (encoded) rings.push(encoded);
    }
  }
  return rings;
}

const topo = JSON.parse(fs.readFileSync(topoPath, "utf8"));
const geo = feature(topo, topo.objects.countries);

const countries = [];
let totalRings = 0;
let totalVerts = 0;

for (const f of geo.features) {
  const id = String(f.id ?? "").padStart(3, "0");
  // Exclude Antarctica (010) to avoid polar wrap artifacts and focus on populated regions
  if (id === "010") continue;
  const rings = extractRings(f.geometry);
  if (rings.length === 0) continue;
  let verts = 0;
  for (const r of rings) verts += r.length / 2;
  totalRings += rings.length;
  totalVerts += verts;
  countries.push({ id, r: rings, _v: verts });
}

// Draw larger countries first so enclave countries (e.g. Lesotho inside South Africa) render cleanly on top
countries.sort((a, b) => b._v - a._v);
const cleanCountries = countries.map(({ id, r }) => ({ id, r }));

fs.mkdirSync(path.dirname(outPath), { recursive: true });
fs.writeFileSync(outPath, JSON.stringify({ scale: 10, countries: cleanCountries }));
const bytes = fs.statSync(outPath).size;
console.log(
  `Generated ${outPath}: ${countries.length} countries, ${totalRings} rings, ${totalVerts} vertices (${(bytes / 1024).toFixed(1)} KB)`
);
