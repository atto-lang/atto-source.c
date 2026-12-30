# Experimental integer actor initialization

## Backend integration

attoc-c now lowers typed integer startup to C11 with checked operations and a serial FIFO local to each guest invocation. The current limits are 16 actors and 128 total messages. The legacy reference Wasm command remains separate. All four existing Cargo tests passed locally. The native.atto example uses one ordinary actor, 1–32 integer fields, a single state assignment and integer mail. Spawns appear in pub fnc main. The conformance driver checks source order, two instances and 11 invalid programs.

Run from the checkout root.

```sh
python3 compiler/actor-init/native.py c
```

## Initial experimental runner

Generated C11 uses a separate struct per child, checked atto_rt operations and a serial schedule. Zero retires the counter and triggers reconstruction.

From the repository root, run these commands with Node.js.

```sh
node compiler/actor-init/check.mjs
node compiler/actor-init/compile.mjs compiler/actor-init/snapshot.atto /tmp/worker-output
```

The output must be a new path. This emits intermediate source. Use the parity runner to compile, link and execute it. For restart.atto supply a third path containing a supervisor snapshot such as `{"seed":"40"}`.

The opt-in frontend accepts one schema with 1–256 required int fields, one immutable startup take, a single scalar assignment with up to 64 projections and up to 16 closed spawn sites. The caller supplies integer literals or statically known locals. The String message is unobserved. The second supported shape is the linked counter in restart.atto. No ambient inheritance, general closures, arbitrary handlers or production isolation guarantees. The default compiler entry point is unchanged. Isolated actors are unsupported.

See [the proposed contract](https://github.com/atto-lang/atto-spec/pull/1181) and [shared cases](https://github.com/atto-lang/atto-spec/pull/1182). The matching branch in atto-lang/atto-compilers-parity-testing is `feature/actor-init-int-v1`. Run `python3 actor-init/verify.py --targets c` from that checkout with sibling repositories. The runner checks shared files for drift.
