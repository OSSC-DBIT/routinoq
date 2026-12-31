# Documentation

| Document | Read it for |
|---|---|
| [Install](install.md) | the one-command installer: what you need, what happens, what to do when it stops |
| [Setup guide](setup.md) | the same by hand and from your own build, step by step (with the deploy order) |
| [Architecture](architecture.md) | the daemons, how they talk, how a change from the admin page is applied, boot order |
| [Network design](network.md) | topology, addresses, firewall zones, packet path, DNS, IPv6, VPN, QoS |
| [Admin page guide](admin-guide.md) | every page of the admin site, parental controls, saving and Confirm |
| [Troubleshooting](troubleshooting.md) | no internet, boot problems and emergency recovery, Wi-Fi, lock-outs |
| [Testing](testing.md) | unit tests, the board's namespace suites, live tests |
| [OSSC-ROUTER.md](OSSC-ROUTER.md) | the complete engineering record: every component, deployment state, results, open items |
| [Status files](status-files.md) | the JSON contracts between the daemons and the admin page |
| [MORNING-CHECKLIST.md](MORNING-CHECKLIST.md) | the day-by-day deployment log |
| [Research pack](research/README.md) | the 2026-12-06 research that started the project |

```mermaid
flowchart LR
    NEW([New here?]) --> SETUP[Install] --> ADMIN[Admin page guide]
    DEV([Developer?]) --> ARCH[Architecture] --> NET[Network design] --> TEST[Testing]
    OPS([Something broken?]) --> TS[Troubleshooting]
```
