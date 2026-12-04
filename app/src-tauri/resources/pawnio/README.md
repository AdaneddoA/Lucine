# Componenti di terze parti incorporati in Lucine

Lucine non scrive un proprio driver kernel (servirebbe una firma Microsoft): incorpora PawnIO,
il driver firmato di namazso, e lo installa da sola quando serve.

| File | Origine | Licenza |
|---|---|---|
| PawnIO_setup.exe (2.2.0, firmato "namazso.eu") | https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0 | GPL-2.0-or-later con eccezione (sorgente: https://github.com/namazso/PawnIO) |
| SmbusPIIX4.bin, SmbusI801.bin (moduli 0.2.12) | https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12 | LGPL-2.1 (vedi COPYING) |

SHA-256 di PawnIO_setup.exe: 1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032
Lucine controlla questo hash prima di avviare l'installer.
