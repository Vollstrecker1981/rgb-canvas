# rgb-canvas

RGB-Beleuchtung unter Linux mit einer modernen Oberfläche. Die Hardware soll
[OpenRGB](https://openrgb.org) ansteuern.

## Stand

Entwurf der Oberfläche mit **simulierten Geräten**. Echte Hardware wird noch nicht angesteuert.

- [x] Schreibtisch mit Effekten und Layout, Geräteliste, Tastaturbedienung
- [ ] Anbindung an OpenRGB (lokal und über das Netzwerk)
- [ ] Audio-Effekt, Einrichtungsassistent, Tray, Profile
- [ ] Dienst ohne Oberfläche (z. B. auf Proxmox)
- [ ] MCP-Server und Home Assistant
- [ ] AppImage zum Herunterladen

## Für die Entwicklung

```bash
cargo run
```

```bash
cargo test
```

Oberfläche: [Slint](https://slint.dev).
