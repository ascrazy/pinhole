// Compares our weeks and renderings with opening_hours.js, the evaluator many OSM tools use.
//   cargo run -- hours --export /tmp/weeks.json
//   npm install --prefix /tmp/ohjs --ignore-scripts opening_hours@3.16.0
//   NODE_PATH=/tmp/ohjs/node_modules TZ=UTC node compare_hours.js /tmp/weeks.json
const fs = require("fs");
const lib = require("opening_hours");
const OpeningHours = lib.default || lib.opening_hours || lib;

const from = new Date(2027, 2, 8);
const to = new Date(2027, 2, 15);
const place = { lat: 52.37, lon: 4.89, address: { country_code: "nl", state: "Noord-Holland" } };

function week(value) {
  const open = [];
  for (const [start, end, unknown] of new OpeningHours(value, place).getOpenIntervals(from, to)) {
    if (unknown) continue;
    const s = (start - from) / 6e4;
    const e = (end - from) / 6e4;
    if (open.length && open[open.length - 1][1] === s) open[open.length - 1][1] = e;
    else open.push([s, e]);
  }
  if (open.length > 1 && open[0][0] === 0 && open[open.length - 1][1] === 10080) {
    open[open.length - 1][1] += open.shift()[1];
  }
  return JSON.stringify(open);
}

let same = 0, rendered = 0, renderedSame = 0;
const differ = [], failed = [];
const weeks = JSON.parse(fs.readFileSync(process.argv[2]));
for (const [value, [ours, text]] of Object.entries(weeks)) {
  const expected = JSON.stringify(ours);
  try {
    if (week(value) === expected) same++;
    else differ.push(value);
  } catch (error) {
    failed.push(value);
  }
  if (text) {
    rendered++;
    if (week(text) === expected) renderedSame++;
    else console.log(`rendering read differently: ${value} -> ${text}`);
  }
}
console.log(`originals: ${same} same, ${differ.length} different, ${failed.length} rejected by opening_hours.js`);
console.log(`our renderings: ${renderedSame}/${rendered} read the same`);
for (const value of differ) console.log(`  different: ${value}`);
for (const value of failed) console.log(`  rejected: ${value}`);
