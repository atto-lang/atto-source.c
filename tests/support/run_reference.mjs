// Run one reference guest Wasm module and print {stdout, status} as JSON.
// A separate process, so the caller can put a time limit on it.
import { readFileSync } from 'node:fs';
import { reference } from './reference.mjs';

const result = await reference(readFileSync(process.argv[2]));
if (!result.status || result.status.startsWith('TRAP:')) throw new Error(result.notExecuted ?? result.status);
process.stdout.write(JSON.stringify(result));
