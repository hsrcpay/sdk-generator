// Smoke test of the built package as a consumer sees it: ESM import, CJS require, declarations, no source maps.
import { createRequire } from "node:module";
import { readdir } from "node:fs/promises";

const EXPECTED = [{% for name in verify_exports %}{{ name | tojson }}{% if not loop.last %}, {% endif %}{% endfor %}];

const fail = (message: string): never => {
  console.error(`verify-dist: ${message}`);
  process.exit(1);
};

const esm = (await import(`${process.cwd()}/dist/index.js`)) as Record<string, unknown>;
const cjs = createRequire(import.meta.url)(`${process.cwd()}/dist/index.cjs`) as Record<string, unknown>;

for (const name of EXPECTED) {
  if (typeof esm[name] === "undefined") fail(`ESM build is missing export ${name}`);
  if (typeof cjs[name] === "undefined") fail(`CJS build is missing export ${name}`);
}

const files = await readdir("dist");
if (files.some((f) => f.endsWith(".map"))) fail("dist must not contain source maps");
for (const f of ["index.js", "index.cjs", "index.d.ts", "index.d.cts"]) {
  if (!files.includes(f)) fail(`dist/${f} is missing`);
}
for (const f of ["index.js", "index.cjs", "index.d.ts"]) {
  if ((await Bun.file(`dist/${f}`).text()).includes("sourceMappingURL")) fail(`dist/${f} references a source map`);
}

const Client = esm.{{ verify_client.class }} as new (o: Record<string, string>) => Record<string, unknown>;
const client = new Client({ {{ verify_client.option }}: {{ verify_client.key | tojson }} });
{% for accessor in verify_client.accessors %}
if (!client.{{ accessor }}) fail("client does not expose {{ accessor }}");
{% endfor %}

console.log("verify-dist: ESM, CJS and declarations are consistent");
