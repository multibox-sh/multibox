# FAQ

### Who is MultiBox developed for?

MultiBox is first-and-foremost itch-scratching.
It's meant to meet my ([@owtaylor](https://github.com/owtaylor)) own development needs.
But there's considerable work that's gone into it to make it work well for the sort of work my team at Red Hat does,
so I hope it will be useful for them too.

And as long as it doesn't get in the way of my overall vision,
I'm happy if it works for other people as well,
and will take feature additions to make it more broadly useful.

### What won't MultiBox do?

- Run remotely on something other than a laptop
- Run autonomous agents triggered by things other than a user prompt
- Reinvent OpenShell, even if it causes friction
- Abstract across multiple container runtimes or virtualization systems
- Support Windows (currently out of scope)

### Why OpenShell? Why Podman? Why krunkit or qemu?

MultiBox is intentionally built out of existing systems,
and in particular the ones that are heavily used and developed at Red Hat.

### Are other backends possible?

OpenShell is strongly tied into the structure of MultiBox.
On the other hand, it's certainly possible to imagine using other OpenShell
compute drivers, or using docker instead of podman to build images.
The important thing is that defaults are easy to get going and work solidly.

### Why doesn't MultiBox have IDE integration?

If people want IDE integration, they typically want VSCode integration.
But VSCode Remote Development is _not_ safe to use inside a sandbox.
There is no security boundary between the frontend and the backend.
Using [VSCode Remote Tunnels](https://code.visualstudio.com/docs/remote/tunnels),
with the `vscode.dev` _web_ interface is probably safe.

But in the end, it's a distraction.
Give your agent a few short snippets to point it in the right direction,
and let it do the work.

### How does MultiBox compare to other similar projects?

Quick answer: I don't know, I haven't tried.
But many of the systems that I'm aware of see running remotely on a server,
perhaps working entirely autonomously, as the gold standard.
MultiBox is the opposite - it doesn't want to grow up!
MultiBox is for human-computer collaboration on your local system.
