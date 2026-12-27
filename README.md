# rgb-canvas

RGB-Beleuchtung unter Linux mit einer modernen Oberfläche. Die Hardware soll
[OpenRGB](https://openrgb.org) ansteuern.

## Stand

Lampen aus **Home Assistant** und PC-Geräte über **OpenRGB** folgen den Effekten.

- [x] 3D-Raum (Grafikkarte über wgpu), Effekte, Geräteliste, Tastaturbedienung
- [x] Standorte und Lichteinstellungen werden gespeichert
- [x] PC-Geräte über OpenRGB (auf demselben PC)
- [ ] Audio-Effekt, Einrichtungsassistent, Tray, Profile
- [x] Dienst ohne PC als Home-Assistant-Add-on
- [x] Lampen über Home Assistant
- [x] MCP-Server für Claude Code und Claude Desktop
- [x] AppImage zum Herunterladen (Testversion)
- [x] Einrichten: Möbel und Geräte hinzufügen, verschieben, löschen
- [x] Grundriss (auch L-Form und schräge Wände) und Raumgröße einstellen

## Ausprobieren

1. Auf GitHub angemeldet rechts auf **Releases → Testversion** gehen und
   `rgb-canvas-x86_64.AppImage` herunterladen.
2. Ausführbar machen: im Dateimanager unter *Eigenschaften → Berechtigungen → Ausführbar*, oder:

```bash
chmod +x ~/Downloads/rgb-canvas-x86_64.AppImage
```

3. Doppelklick auf die Datei, oder:

```bash
~/Downloads/rgb-canvas-x86_64.AppImage
```

**Startet nichts?** Starte die Datei im Terminal und lies die Meldung. Kommt
"Keine nutzbare Grafikkarte", fehlt meist der Vulkan-Treiber (CachyOS/Arch: `vulkan-radeon`,
`nvidia-utils` oder `vulkan-intel`). Behelfsweise geht es ohne Grafikkarte, aber langsam:

```bash
SLINT_WGPU_CPU=1 ~/Downloads/rgb-canvas-x86_64.AppImage
```

**Lampen aus Home Assistant verbinden**

1. In Home Assistant links unten auf deinen Namen, Reiter **Sicherheit**, ganz unten
   **Langlebige Zugriffstoken** → Token erstellen und kopieren.
2. In rgb-canvas auf **Geräte**: Adresse (z. B. `homeassistant.local:8123`) und Token eintragen,
   **Verbinden**.
3. Bei jeder gewünschten Lampe **In den Raum**. Heißt dort schon ein Gerät so, wird es
   verbunden. **Finden** lässt die Lampe blinken.
4. Oben **Lampen steuern** einschalten. Beim Ausschalten und beim Beenden bekommt jede Lampe
   ihren vorherigen Zustand zurück.

Jede Lampe und jeder Streifen hat über Home Assistant **eine** Farbe. Folgt eine Lampe nur
ruckelnd oder gar nicht, neben ihrem Namen **normal** auf **träge** stellen. Stürzt die App ab,
wird der alte Zustand nicht wiederhergestellt.

Das Token steht in `~/.config/rgb-canvas/homeassistant.json`, nur für deinen Benutzer lesbar.
**Trennen** löscht die Datei. Bei `http://` geht es unverschlüsselt durchs Heimnetz.

**Geräte am PC (Tastatur, Maus, Lüfter, RAM)**

1. OpenRGB installieren:

```bash
sudo pacman -S openrgb
```

2. OpenRGB einmal starten und prüfen, welche Geräte erscheinen und sich einfärben lassen. Fehlen
   RAM oder Mainboard, fehlt meist der Zugriff auf den SMBus (`i2c-dev`, dazu `i2c-piix4` bei AMD
   oder `i2c-i801` bei Intel). Danach OpenRGB wieder beenden.
3. In rgb-canvas: **Geräte → Am PC → Im Hintergrund steuern**. Das startet OpenRGB (nur lokal
   erreichbar) und einen kleinen Dienst von rgb-canvas, jetzt und bei jeder Anmeldung.
4. Bei jedem Gerät **In den Raum**, dann oben **Licht steuern** einschalten. Beim Ausschalten
   bekommt jedes Gerät seinen vorherigen Modus zurück, soweit OpenRGB ihn kennt.

Erscheint eine Logitech G203 in OpenRGB doppelt oder nimmt nur jeden zweiten Farbwechsel an: unter
**Unterstützte Geräte** den Haken bei „Logitech HID++ 2.0“ entfernen und OpenRGB neu starten.

Flackert ein Gerät, neben seinem Namen **schnell** auf **normal** oder **träge** stellen (Mäuse
stehen von selbst auf **normal**).

Die App-Datei danach nicht verschieben, sonst **Abschalten** und neu einrichten.

**Ohne PC weiterlaufen lassen (Home-Assistant-Add-on)**

Für Home Assistant OS, z. B. als VM auf Proxmox:

1. In Home Assistant: **Einstellungen → Apps** (früher *Add-ons*) → **App-Store**, oben rechts
   **⋮ → Repositories**, diese Adresse hinzufügen:

```
https://github.com/Vollstrecker1981/rgb-canvas
```

2. **rgb-canvas** installieren, starten, **In der Seitenleiste anzeigen** einschalten.
3. Die Seite **rgb-canvas** öffnen, unten **PC-App koppeln** aufklappen und den Schlüssel kopieren.
4. In der PC-App: **Geräte → Dienst ohne PC → Koppeln**.

Der Dienst legt vier Helfer für Automationen an (Lampen, Effekt, Helligkeit, Tempo).

**Claude das Licht steuern lassen (MCP)**

Voraussetzung: Der Dienst läuft und die App ist gekoppelt.

1. Die App-Datei an einen Ort legen, an dem sie bleibt.
2. **Geräte → Dienst ohne PC → Claude einrichten**. Das trägt die App bei Claude Code und Claude
   Desktop ein (bei Claude Desktop mit Sicherungskopie der Einstellungsdatei).
3. Claude neu starten. Beispiele: „Was leuchtet gerade?“, „Alles warmes Orange“, „Mach Lava mit
   40 %“, „Sofa Light aus“, „Welche Lampe ist Moodlight 1?“

Claude startet dafür `rgb-canvas mcp`. Das geht nur im Heimnetz und braucht die App nicht offen.

**Raum einrichten**

Oben links auf **Einrichten**. Unten Möbel oder Geräte hinzufügen, in der Ansicht an den Platz
ziehen. Was auf einem Möbelstück steht, wandert mit. *Entf* löscht das Gewählte, *Strg+Z* oder
**Rückgängig** nimmt einen Schritt zurück. Mit **Fertig eingerichtet** sind die Möbel wieder fest.

**Grundriss:** Im Einrichten-Modus auf **Grundriss**. Ecken ziehen, mit einem Plus auf einer
Wand eine neue Ecke setzen, mit *Entf* die gewählte Ecke entfernen. Darunter Breite, Tiefe und
Raumhöhe.

**Worauf beim Testen achten**

- Läuft die Bewegung der Farben flüssig, auch beim Drehen des Raums?
- Lassen sich die Geräte leicht greifen und dorthin ziehen, wo du sie willst?
- Sind nach einem Neustart alle Standorte noch da?
- Ist alles ohne Erklärung verständlich?

Die Einstellungen liegen in `~/.config/rgb-canvas/config.json`. Löschen setzt alles zurück.
Welcher Stand läuft, steht unter *Geräte → Über rgb-canvas*.

## Für die Entwicklung

```bash
cargo run
```

```bash
cargo test
```

Den Dienst ohne Add-on starten (Zugang über `RGB_HA_URL` und `RGB_HA_TOKEN`):

```bash
RGB_DATA=./daten RGB_INGRESS_FROM=127.0.0.1 cargo run --no-default-features --bin rgb-canvasd
```

Neue Version des Add-ons: `version` in `addon/config.yaml` hochzählen.

Oberfläche: [Slint](https://slint.dev).
