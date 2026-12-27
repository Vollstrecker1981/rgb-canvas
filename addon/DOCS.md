# rgb-canvas

Lässt deine Lampen Lichteffekten folgen, auch wenn der PC aus ist.

## Erste Schritte

1. **Starten** und **In der Seitenleiste anzeigen** einschalten.
2. Links in der Seitenleiste **rgb-canvas** öffnen und ganz unten **PC-App koppeln** aufklappen.
3. Am PC in rgb-canvas: **Geräte → Dienst ohne PC → Koppeln**, Adresse deines Home Assistant
   (z. B. `homeassistant.local`) und den Schlüssel eintragen.
4. Die App überträgt deinen Raum. Jetzt **Lampen steuern** einschalten.

## Automationen

Der Dienst legt vier Helfer an, die du wie jede andere Entität nutzen kannst:

| Helfer | Wirkung |
| --- | --- |
| rgb-canvas Lampen | an: Lampen folgen dem Effekt. aus: vorheriger Zustand |
| rgb-canvas Effekt | Effekt wählen |
| rgb-canvas Helligkeit | 0 bis 100 % |
| rgb-canvas Tempo | 10 bis 300 % |

## Claude das Licht steuern lassen

Mit Claude Code oder Claude Desktop am PC:

1. In der gekoppelten PC-App: **Geräte → Dienst ohne PC → Claude einrichten**.
2. Claude neu starten und zum Beispiel sagen: „Mach Lava mit 40 %“ oder „Licht aus“.

Die App-Datei danach nicht verschieben, sonst noch einmal **Claude einrichten**.

## Gut zu wissen

- Solange die App gekoppelt ist, steuert nur der Dienst die Lampen.
- Port 8765 ist für die PC-App im Heimnetz. Die Verbindung ist unverschlüsselt; gib den Port
  nicht ins Internet frei.
