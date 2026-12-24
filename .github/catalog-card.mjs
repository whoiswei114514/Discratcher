// Draws the library card the README shows: how many calibrations, how many people
// sent them, the newest contributors' avatars, and when the library last changed.
// Run by the Catalog workflow after the index is built:
//   node .github/catalog-card.mjs site/index.json site
// Writes library.zh.svg and library.en.svg next to the index.
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const [indexPath, outDir] = process.argv.slice(2)
const entries = JSON.parse(readFileSync(indexPath, 'utf8'))
const count = entries.length

// GitHub logins ignore case, so one person never counts twice.
// Track each person's earliest calibration so "recent" highlights newly joined contributors.
const byPerson = new Map()
for (const e of entries) {
  const login = (e.contributor || '').trim()
  if (!login) continue
  const key = login.toLowerCase()
  const ts = e.createdAt ? Date.parse(e.createdAt) : NaN
  const issueNum = Number(String(e.id || '').replace(/^issue-/, '')) || 0
  const cur = byPerson.get(key)
  if (!cur) {
    byPerson.set(key, {
      login,
      firstAt: Number.isFinite(ts) ? ts : Infinity,
      firstIssue: issueNum,
    })
  } else {
    if (Number.isFinite(ts) && ts < cur.firstAt) {
      cur.firstAt = ts
      cur.login = login
    }
    if (issueNum && (!cur.firstIssue || issueNum < cur.firstIssue)) {
      cur.firstIssue = issueNum
    }
  }
}

const people = byPerson.size
const hasValidDate = (p) => Number.isFinite(p.firstAt)
const newestContributors = [...byPerson.values()]
  .sort((a, b) => {
    if (hasValidDate(a) !== hasValidDate(b)) return hasValidDate(a) ? -1 : 1
    if (hasValidDate(a) && a.firstAt !== b.firstAt) return b.firstAt - a.firstAt
    if (a.firstIssue !== b.firstIssue) return b.firstIssue - a.firstIssue
    return a.login.toLowerCase().localeCompare(b.login.toLowerCase())
  })
  .slice(0, 3)

// The newest calibration, not the build: a rating or a manual refresh is not new data.
const newest = entries.map((e) => e.createdAt).filter(Boolean).sort().at(-1)
// The project lives in UTC+8, and a date alone reads wrong a day either side of midnight.
const day = (iso) => new Date(new Date(iso).getTime() + 8 * 3600e3).toISOString().slice(0, 10)
const updated = newest ? day(newest) : '—'

const esc = (s) =>
  String(s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')

const FALLBACK_COLORS = ['#6366f1', '#ec4899', '#14b8a6', '#f59e0b', '#8b5cf6']
function fallbackColor(login) {
  let hash = 0
  for (const ch of login.toLowerCase()) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0
  return FALLBACK_COLORS[hash % FALLBACK_COLORS.length]
}

// GitHub's README image proxy blocks external <image href="https://..."> inside SVGs,
// so avatars must be fetched during the workflow and inlined as base64 data URIs.
async function fetchAvatarDataUri(login) {
  const url = `https://github.com/${encodeURIComponent(login)}.png?size=64`
  try {
    const res = await fetch(url, {
      signal: AbortSignal.timeout(5000),
      headers: { 'User-Agent': 'discratcher-catalog-card' },
    })
    if (!res.ok) return null
    const rawType = (res.headers.get('content-type') || '').split(';')[0].trim().toLowerCase()
    if (!rawType.startsWith('image/')) return null
    const buf = Buffer.from(await res.arrayBuffer())
    if (!buf.length || buf.length > 64 * 1024) return null
    return `data:${rawType};base64,${buf.toString('base64')}`
  } catch {
    return null
  }
}

// Draw oldest on the left and newest on the right so the newest avatar sits on top.
const avatars = await Promise.all(
  [...newestContributors].reverse().map(async (p) => ({
    login: p.login,
    dataUri: await fetchAvatarDataUri(p.login),
  })),
)

// Conservative width estimate so overlapping avatars never collide with the label text.
function estimateTextWidth(str) {
  let w = 0
  for (const ch of str) {
    if (ch >= '\u2e80') w += 14.5
    else if (ch === ' ') w += 4
    else if (/[ilIjtfr.,]/.test(ch)) w += 4.5
    else if (/[mwMW]/.test(ch)) w += 10
    else if (/[0-9A-Z]/.test(ch)) w += 8.5
    else w += 7.5
  }
  return Math.ceil(w)
}

function renderAvatarStack(peopleText) {
  if (!avatars.length) return ''
  const step = 15
  const diameter = 22
  const stackWidth = diameter + (avatars.length - 1) * step
  const gap = 10
  const startX = 460 - estimateTextWidth(peopleText) - gap - stackWidth
  const items = avatars
    .map((av, i) => {
      const tx = i * step
      const inner = av.dataUri
        ? `<image href="${av.dataUri}" x="1" y="1" width="22" height="22" preserveAspectRatio="xMidYMid slice" clip-path="url(#avClip)"/>`
        : `<g clip-path="url(#avClip)"><rect width="24" height="24" fill="${fallbackColor(av.login)}"/><text x="12" y="16" text-anchor="middle" font-size="11" font-weight="600" fill="#ffffff">${esc(av.login.charAt(0).toUpperCase())}</text></g>`
      return `<g transform="translate(${tx} 0) scale(0.9167)"><title>${esc(av.login)}</title><circle class="ring-bg" cx="12" cy="12" r="12.5"/>${inner}<circle class="av-ring" cx="12" cy="12" r="11"/></g>`
    })
    .join('\n    ')
  return `<g transform="translate(${startX} 51)">\n    ${items}\n  </g>`
}

const recentNames = newestContributors.map((p) => `@${p.login}`).join(', ')
const text = {
  zh: {
    title: '标定库',
    unit: '份光盘标定',
    people: `${people} 位贡献者`,
    updated: `更新于 ${updated}`,
    recent: recentNames ? `，最新贡献者 ${recentNames}` : '',
  },
  en: {
    title: 'Calibration library',
    unit: count === 1 ? 'disc calibration' : 'disc calibrations',
    people: people === 1 ? '1 contributor' : `${people} contributors`,
    updated: `Updated ${updated}`,
    recent: recentNames ? `, newest: ${recentNames}` : '',
  },
}

function card(t) {
  const digits = String(count).length
  // The unit starts after the number, which is set in a wider weight.
  const unitX = 94 + digits * 19 + 8
  const aria = `${t.title}: ${count} ${t.unit}, ${t.people}${t.recent}, ${t.updated}`
  return `<svg xmlns="http://www.w3.org/2000/svg" width="480" height="96" viewBox="0 0 480 96" role="img" aria-label="${esc(aria)}">
  <defs>
    <!-- Gradients and diffraction sheen match docs/logo.svg -->
    <linearGradient id="dViolet" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#A56BFF"/>
      <stop offset="1" stop-color="#7B36F2"/>
    </linearGradient>
    <linearGradient id="dRainbow" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#FF7AA8"/>
      <stop offset="0.3" stop-color="#FFD36B"/>
      <stop offset="0.55" stop-color="#7CF0B4"/>
      <stop offset="0.8" stop-color="#7CC4FF"/>
      <stop offset="1" stop-color="#C9A8FF"/>
    </linearGradient>
    <filter id="dSoft" x="-50%" y="-50%" width="200%" height="200%">
      <feGaussianBlur stdDeviation="2.0"/>
    </filter>
    <clipPath id="donut">
      <path fill-rule="evenodd" d="M-27,0 A27,27 0 1,0 27,0 A27,27 0 1,0 -27,0 Z M-6,0 A6,6 0 1,1 6,0 A6,6 0 1,1 -6,0 Z"/>
    </clipPath>
    <clipPath id="avClip">
      <circle cx="12" cy="12" r="11"/>
    </clipPath>
  </defs>
  <style>
    .bg { fill: #ffffff; stroke: #e4e2ec; }
    .ring-bg { fill: #ffffff; }
    .av-ring { fill: none; stroke: #1d1b24; stroke-opacity: 0.1; stroke-width: 1; }
    .ink { fill: #1d1b24; }
    .muted { fill: #6e6a7c; }
    text { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", "Noto Sans CJK SC", sans-serif; }
    @media (prefers-color-scheme: dark) {
      .bg { fill: #16151b; stroke: #2c2a35; }
      .ring-bg { fill: #16151b; }
      .av-ring { stroke: #f2f0f7; stroke-opacity: 0.14; }
      .ink { fill: #f2f0f7; }
      .muted { fill: #9a96a8; }
    }
  </style>
  <rect class="bg" x="0.5" y="0.5" width="479" height="95" rx="12"/>
  <g transform="translate(48 48)">
    <g clip-path="url(#donut)">
      <circle r="27" fill="url(#dViolet)"/>
      <g filter="url(#dSoft)" opacity="0.85">
        <path d="M0 0 L12.5 -32.7 A35 35 0 0 1 30.8 -16.6 Z" fill="url(#dRainbow)"/>
        <path d="M0 0 L-12.5 32.7 A35 35 0 0 1 -30.8 16.6 Z" fill="url(#dRainbow)"/>
      </g>
    </g>
    <circle r="9.5" fill="none" stroke="#ffffff" stroke-opacity="0.28" stroke-width="1"/>
    <circle r="6" fill="none" stroke="#7B36F2" stroke-opacity="0.3" stroke-width="0.8"/>
  </g>
  <text class="muted" x="94" y="34" font-size="13">${esc(t.title)}</text>
  <text class="ink" x="94" y="68" font-size="32" font-weight="700">${count}</text>
  <text class="ink" x="${unitX}" y="67" font-size="14">${esc(t.unit)}</text>
  <text class="muted" x="460" y="34" font-size="13" text-anchor="end">${esc(t.updated)}</text>
  ${renderAvatarStack(t.people)}
  <text class="ink" x="460" y="67" font-size="14" text-anchor="end">${esc(t.people)}</text>
</svg>
`
}

for (const lang of ['zh', 'en']) writeFileSync(join(outDir, `library.${lang}.svg`), card(text[lang]))
