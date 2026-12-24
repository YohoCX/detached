# Ports go both ways between paired machines

Decided 2026-12-22 by the owner; not built yet ([backlog](../BACKLOG.md)).

- A program on one machine can be seen on another as `localhost`, in either direction: a server's backend on the laptop, or
  a service on the laptop for a backend on the server.
- The way to the laptop needs its owner's consent, given apart from pairing.
- `Connect a port`: what (the listening programs of all machines, or a number), on which machine to show it, then the line
  `localhost:9000`. It lasts until it is disconnected or its mission ends.
- A taken port: another one, or stop that program, which is named, and take its place. An agent takes another one, and stops
  only what its own mission started.
- Databases for missions go through `pg-dev` and `redis-dev`, one server with a database and a user per mission,
  which go with it; without them on the machine this part is absent. Their secrets show in no chat and no log.
- Docker of another machine is as good as an account there, so it is reached only where agents may work.
  It needs a Unix socket forwarded. A folder of this machine is not mounted there: such a build runs as a worker there.
- Nothing opens to the outside.

Rejected: a page of named Services (one more notion for what a port already is).
