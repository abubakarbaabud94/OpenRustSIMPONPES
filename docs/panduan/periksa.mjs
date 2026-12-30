// Checks the guide without a network: every relative link, anchor and picture
// exists, every picture has an alternative text and is used, and every page is in
// the table of contents. Links to other sites are not opened.
//
//   node docs/panduan/periksa.mjs [FOLDER WITH THE MARKDOWN]

import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(process.argv[2] ?? fileURLToPath(new URL('src', import.meta.url)));
const files = readdirSync(root, { recursive: true }).map((file) => join(root, file));
const pages = files.filter((file) => file.endsWith('.md'));
const pictures = files.filter((file) => /\.(png|jpe?g|gif|svg|webp)$/i.test(file));
const problems = [];

/** The text with the code blocks emptied, so that the line numbers stay. */
function withoutBlocks(text) {
  let fence = null;
  return text.split(/\r?\n/).map((line) => {
    const mark = line.match(/^\s*(?:>\s*)*(`{3,}|~{3,})/)?.[1];
    if (fence) {
      if (mark?.startsWith(fence)) fence = null;
      return '';
    }
    fence = mark ?? null;
    return fence ? '' : line;
  });
}

/** The anchors of a page, made as mdBook and GitHub do. */
function anchorsOf(lines) {
  const seen = new Map();
  const anchors = new Set();
  for (const line of lines) {
    const heading = line.match(/^#{1,6}\s+(.+?)\s*#*$/)?.[1];
    if (!heading) continue;
    const id = heading
      .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
      .toLowerCase()
      .replace(/[^\p{L}\p{N}\s_-]/gu, '')
      .replace(/\s/g, '-');
    const count = seen.get(id) ?? 0;
    seen.set(id, count + 1);
    anchors.add(count ? `${id}-${count}` : id);
  }
  return anchors;
}

const linesOf = new Map(pages.map((page) => [page, withoutBlocks(readFileSync(page, 'utf8'))]));
const anchors = new Map([...linesOf].map(([page, lines]) => [page, anchorsOf(lines)]));
const linked = new Set();
const listed = new Set();
let count = 0;

for (const [page, lines] of linesOf) {
  // A link can go on in the next line, so the page is searched as a whole.
  const text = lines.join('\n').replace(/(`+)(?!`)[\s\S]*?[^`]\1(?!`)/g, (code) => code.replace(/[^\n]/g, '-'));
  const links = [
    ...text.matchAll(/(!?)\[((?:[^\[\]]|\[[^\]]*\])*)\]\(\s*<?([^)\s>]+)>?[^)]*\)/g),
    ...text.matchAll(/<(img|a)\b(?:(?=[^>]*?\balt="([^"]*)")|)[^>]*?\b(?:src|href)="([^"]*)"/g),
  ];
  for (const { index, 1: kind, 2: label = '', 3: target } of links) {
    const place = `${relative(root, page)}:${text.slice(0, index).split('\n').length}`;
    const isPicture = kind === '!' || kind === 'img';
    count += 1;
    if (isPicture && !label.trim()) problems.push(`${place}: gambar tanpa teks alternatif: ${target}`);
    if (/^[a-z][a-z0-9+.-]*:|^\/\//i.test(target)) {
      if (isPicture) problems.push(`${place}: gambar dari situs lain: ${target}`);
      continue;
    }
    const [path, anchor] = decodeURIComponent(target).split('#');
    const file = path ? resolve(dirname(page), path) : page;
    if (relative(root, file).startsWith('..')) {
      problems.push(`${place}: tautan keluar dari buku: ${target}`);
    } else if (!existsSync(file)) {
      problems.push(`${place}: tidak ada: ${target}`);
    } else {
      linked.add(file);
      if (relative(root, page) === 'SUMMARY.md') listed.add(file);
      if (anchor !== undefined && !anchors.get(file)?.has(anchor)) {
        problems.push(`${place}: jangkar tidak ada: ${target}`);
      }
    }
  }
}

for (const picture of pictures) {
  if (!linked.has(picture)) problems.push(`${relative(root, picture)}: gambar tidak dipakai`);
}
for (const page of pages) {
  if (relative(root, page) !== 'SUMMARY.md' && !listed.has(page)) {
    problems.push(`${relative(root, page)}: tidak ada di SUMMARY.md`);
  }
}

if (problems.length > 0) {
  console.error(problems.join('\n'));
  console.error(`${problems.length} masalah`);
  process.exit(1);
}
console.log(`${pages.length} halaman, ${count} tautan, ${pictures.length} gambar: semua benar`);
