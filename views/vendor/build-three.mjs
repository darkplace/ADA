// Vendored asset generator. Temporary dependencies: three@0.187.0, esbuild@0.27.0.
// node /absolute/path/build-three.mjs /absolute/path/dependencies
import { createRequire } from 'node:module';
import { readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
const require = createRequire(`${process.argv[2]}/package.json`);
const { build } = require('esbuild');
const version = JSON.parse(await readFile(`${process.argv[2]}/node_modules/three/package.json`, 'utf8')).version;
const result = await build({
  entryPoints: [fileURLToPath(new URL('./three-entry.js', import.meta.url))],
  nodePaths: [`${process.argv[2]}/node_modules`],
  bundle: true, format: 'iife', globalName: 'ViewerThree', minify: true,
  legalComments: 'inline', write: false, target: 'es2020',
});
const bundle = result.outputFiles[0].text;
const license = await readFile(`${process.argv[2]}/node_modules/three/LICENSE`, 'utf8');
await writeFile(new URL('./three-LICENSE.txt', import.meta.url), license);
await writeFile(new URL('./three-bundle.ts', import.meta.url),
  `// Generated with build-three.mjs. three ${version}; IIFE: ${Buffer.byteLength(bundle)} bytes.\n` +
  `export const threeVersion = ${JSON.stringify(version)};\n` +
  `export const threeBundle = ${JSON.stringify(bundle)};\n`);
console.log(`three ${version}; IIFE ${Buffer.byteLength(bundle)} bytes`);
