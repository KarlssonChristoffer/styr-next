# Styr

Min privata arbetsmiljö för kodagenter på Windows. Första målet är en riktig uppgift från fråga till granskad pull request, med tråden kvar när fönstret öppnas igen.

## Plan för första granskningen

- Flytta endast den nya arbetsytan från ny-styr (57b54c8), inklusive server och fönster för SSH (b83224c och 0cd3c19). Bevara appens identitet, API, lagringsformat och låsta beroenden.
- Gör bygg- och testsökvägar oberoende av gamla Hub. Kontrollera att fönster, server och Windows-paket byggs även om macOS står i kö.
- Dokumentera ansvar, hot, återställning och mätningar. Devkit kontrollerar ändringar. Administratörsjobb går via Countersign. Ingen driftändring i homelab.
- Prova felande kontroll före rättning, kör tester, bygg en installationsfil och låt en andra agent granska. Ingen automatisk publicering.
- Prova själv genom att starta en uppgift i en provmapp, stänga och öppna fönstret och svara i samma tråd. Kontrollera att det syns vems tur det är och att inget svar försvunnit.
