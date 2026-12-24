# Styr

**I en mening:** Styr är fönstret där jag startar, följer, styr och avslutar mina kodagenter, utan att behöva en terminal.

## Vad som är viktigt

1. Chatten känns minst lika snabb och tydlig som Claude Code. Jag ser alltid vad som händer och vems tur det är.
2. Inget försvinner. En tråd överlever att fönstret stängs, att Styr startar om och att datorn gör det.
3. Hellre få saker som är riktigt bra än många som är halvklara.

**Försöker inte vara:** övervakning, loggar, statistik, maskinhantering, nyckelvalv, granskning av pull requests eller ett eget
sätt att ge agenter regler. Det finns redan på andra ställen. Styr använder `claude` som det är installerat, med dess
regler, kommandon och inloggning.

## Vad den nya versionen ska klara

Det här repot innehåller bara nya Styr. Gamla Hub ligger kvar i det publika repot.

- [ ] Starta en tråd: välj mapp, skriv, skicka.
- [ ] Se direkt vad som händer: startar, tänker, skriver, kör ett kommando, väntar på mig.
- [ ] Styra mitt i arbetet utan att avbryta det, och stoppa när jag vill.
- [ ] Svara på frågor, godkänna eller neka, och läsa en plan innan den körs.
- [ ] Se alla trådar efter vems tur det är: min tur, arbetar, klart.
- [ ] Fortsätta en tråd efter att Styr eller datorn har startat om.
- [ ] En riktig uppgift går från fråga till pull request på Windows.
- [ ] Trådar på en annan maskin över vanlig SSH. Inget om en viss maskin eller ett visst nätverk skrivs in i koden.
- [ ] Diktering.

**Lämnat med flit:** självuppdatering, delning av nycklar mellan maskiner, egna agenter i bakgrunden, statistik, teman, telefonappen.

## Hur bra ser ut

- Följ gränserna för server, fönster och skal i AGENTS.md.
- En fil gör en sak. Ingen funktion byggs innan den behövs i listan ovan.

## Bestämt

- 2026-12-24: Styr pratar direkt med programmet `claude` (`stream-json`), inte genom ett mellanlager. Korta prov gav första
  texten efter 1,2–2,2 s vid kall start och 0,6–0,7 s i en tråd som redan var igång. Gamla Styrs logg visade 8,8 och 3,7 s till
  första livstecknet, med längre och riktiga frågor.
- 2026-12-24: "Tillåt i den här tråden" använder Claude Codes egna regler. Styr tolkar inte kommandon själv.
- 2026-12-24: En liten server håller trådarna och ett fönster visar dem, så att arbetet fortsätter när fönstret stängs.

## Första arbetsveckan

[Så samordnar vi arbetet och lämnar över till nästa session](SAMORDNING.md).

1. Börja med en lokal provuppgift från fråga till PR. Neka en åtgärd och kontrollera att den inte utförs. Prova sedan omstart och ett avbrott. Vänta med 1.0 tills installation, återställning och hela kedjan med en riktig agent har fungerat.
2. Ha en verklig agent aktiv under arbetspasset. När du behöver byta till terminalen, anteckna exakt vad du försökte göra, vad du såg och vad du förväntade dig. Lämna inga privata konversationer i ett ärende.
3. Mät tio lika frågor vid kall start och tio i en öppen tråd på samma dator, modell och mapp. Skilj tiden till synlig bekräftelse från tiden till agentens första text. Anteckna median och långsammaste försök. Jämför med samma uppgift direkt i Claude Code. Äldre siffror ovan kommer från olika frågor.
4. Prioritera förlorat arbete, fel behörigheter, hängningar och återkommande friktion. Följ upp efter en vecka med hur ofta du behövde lämna Styr och varför. Låt övriga idéer vänta.

## Provat i den privata versionen 0.3.0

- [x] En riktig Claude-agent skapade en egen arbetskopia i ett tomt Git-projekt på Windows. Efter omstart av motorn och återöppning av databasen fortsatte den i samma katalog och mindes testordet.
- [x] Godkännande av SSH-mapp och återställning av text provades i Firefox, Chrome och WebKit med simulerade serversvar.
- [ ] Prova det installerade fönstret på PC:n med en verklig arbetsuppgift från fråga till PR. Testa även omstart av datorn.
- [ ] Prova i workshop först när Claude kan startas via vanlig SSH.
