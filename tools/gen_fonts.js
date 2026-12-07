/* Downloads the latin subsets of the UI fonts from Google Fonts and rewrites
   the CSS to local ./fonts/ paths, so the app works fully offline. */
const fs = require('fs');
const path = require('path');

const UA = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36';
const URL = 'https://fonts.googleapis.com/css2?family=Chakra+Petch:wght@500;600;700&family=Rajdhani:wght@500;600;700&family=JetBrains+Mono:wght@400;600;800&display=swap';

(async () => {
  const res = await fetch(URL, { headers: { 'User-Agent': UA } });
  if (!res.ok) throw new Error('css2 http ' + res.status);
  const css = await res.text();
  const outDir = path.join(__dirname, '..', 'frontend', 'fonts');
  fs.mkdirSync(outDir, { recursive: true });

  let out = '';
  let n = 0;
  const re = /\/\*\s*([a-z-]+)\s*\*\/\s*(@font-face\s*\{[\s\S]*?\})/g;
  let m;
  while ((m = re.exec(css)) !== null) {
    const subset = m[1];
    if (subset !== 'latin') continue;
    let block = m[2];
    const um = block.match(/url\((https:[^)]+\.woff2)\)/);
    if (!um) continue;
    const fam = (block.match(/font-family:\s*'([^']+)'/) || [])[1];
    const wt = (block.match(/font-weight:\s*(\d+)/) || [])[1] || '400';
    if (!fam) continue;
    const file = `${fam.replace(/\s+/g, '')}-${wt}.woff2`;
    const fr = await fetch(um[1]);
    if (!fr.ok) throw new Error('font http ' + fr.status + ' ' + um[1]);
    fs.writeFileSync(path.join(outDir, file), Buffer.from(await fr.arrayBuffer()));
    block = block.replace(um[1], './fonts/' + file);
    out += block + '\n';
    n++;
  }
  fs.writeFileSync(path.join(__dirname, '..', 'frontend', 'fonts.css'), out);
  console.log(`fonts.css written, ${n} faces, files in ${outDir}`);
})().catch(e => { console.error(e); process.exit(1); });
