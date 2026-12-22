# Ports go both ways between paired machines

Decided 2026-12-22 by the owner; built after 0.11.0 ([the plan](../plans/0.11.0.md), block E).

- A program on one machine can be seen on another as `localhost`, in either direction: a server's backend on the laptop, or
  a service on the laptop for a backend on the server.
- The way to the laptop needs its owner's consent, given apart from pairing.
- A taken port: another one, or stop that program and take its place. An agent stops only what its own mission started.
- Databases for missions go through `pg-dev` and `redis-dev`, one server with a database per mission. Their secrets show in
  no chat and no log.
- Docker of another machine is as good as an account there, so it is reached only where agents may work.
- Nothing opens to the outside.

Rejected: a page of named Services (one more notion for what a port already is).
