# Security

This is a research preview, not a product. Nobody has audited it, and nothing here should protect real data or run code that you don't trust.

## Reporting a vulnerability

Please don't open a public issue. Use [GitHub's private form](https://github.com/jiayaoqijia/rattle-arm/security/advisories/new). Say which commit you looked at, how to reproduce the problem, and what an attacker could do with it.

Reports are handled as time allows, and fixes go to the main branch only.

## What counts

- A program with a verdict that has undefined behavior on a Mac or on Linux for ARM, or breaks its contract there
- `mirc` or the runtime compiling a program to something other than its MIR says
- A verdict from the port for a program that x86-64 Linux refuses
- A system call that does something else than on x86-64 Linux and reports success

## What doesn't

- The limits that [the README](README.md#what-works) and [the port's own](rattle/macos/README.md#what-differs-from-x86-64-linux) already list
- Programs that were built without proofs, for which Rattle promises nothing
- Hostile build files, caches or source code, which neither Rattle nor this port defends against
- Bugs in Rattle or AnTT themselves, which go to [upstream](https://github.com/anthropics/rattle), and the holes that [its threat model](rattle/docs/THREAT_MODEL.md) already lists
