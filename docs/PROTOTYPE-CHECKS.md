# Vad vi har provat i Styr
<!-- för: Christoffer -->
<!-- covers: docs/PROJECT.md, server/tests/, server/src/threads.rs, server/src/claude.rs, server/src/ssh.rs, server/src/main.rs, shell/src/main.rs, app/src/lib/, app/src/parts/, tests/, .github/workflows/styr.yml -->

**Bas för protokollet är [#4, `09c2ad22`](https://github.com/KarlssonChristoffer/styr-next/pull/4) den 24 december 2026.**
Fönstret har klarat ett prov med en riktig Styr-server och en låtsasagent. En riktig agent har klarat ett separat prov genom servern.
Det återstår att visa att hela kedjan fungerar i det installerade Windows-fönstret och att arbetet går att återställa.

## Vad underlaget visar

- **Automatiska kontroller.** [Körningen för #4](https://github.com/KarlssonChristoffer/styr-next/actions/runs/51549502013)
  klarade alla fem jobb, även bygget av Windows-paketet. Loggarna visar 47 godkända servertester per system på Windows, Linux och macOS
  samt 46 apptester. Tre prov kördes inte på något av systemen. De gäller en riktig lokal agent, ett saknat fjärrprogram och en hastighetsmätning.
  Bygget säger inget om installation på din dator.
- **Fönstret i #4.** I Firefox, Chrome och WebKit gav sökning med Ctrl+K, nedåtpil och Enter noll svar på en öppen fråga.
  Ett avsiktligt engångsgodkännande från skrivrutan gav exakt ett svar. Det provet använde simulerade serversvar.
  I ett separat prov med riktig HTTP, WebSocket, `styrd`, egen SQLite-databas och `fake_claude` startades servern om på ny port.
  Efter nästa meddelande fanns en tråd, två användarmeddelanden och två svar i varje webbläsare. Båda proven beskrivs i #4
  och körs separat från GitHub-jobben. Tre lokala tester av utkorgen föll en gång vid tidsgränsfel och klarade omkörningen.
- **Riktig agent i [#3, `6e377c2c`](https://github.com/KarlssonChristoffer/styr-next/pull/3).** Serverkoden är densamma som i #4.
  På Windows mindes agenten ett ord i samma provkopia efter omstart. De två svaren tog 3 654 och 3 786 ms till färdigt svar.
  Fyra separata Windows-tester med låtsasagent missade först ett kort verktygssteg under belastning. De klarade sedan både
  en sekventiell och en parallell körning. [Alla fem jobb för #3 gick igenom](https://github.com/KarlssonChristoffer/styr-next/actions/runs/51547716703).
- **SSH i #3.** Först saknades `claude` i workshop. Felet syntes och samma meddelande-id gav ingen dubblett efter omstart.
  Efter godkänd installation och inloggning gav en riktig fjärragent två korrekta svar med samma samtals-id över en serveromstart.
  Ett upprepat meddelande-id gav en enda post. Första HTTP-försöket misslyckades vid sändning. Omkörningen hade 35 sekunders
  tidsgräns i stället för 8. Orsaken är okänd. Uppgiften om saknat program i [driftguiden](DRIFT.md) avser den tidigare kontrollen.

De manuella resultaten ovan är rapporterade i #3 och #4. De upprepades inte vid dokumentgranskningen.
`server/tests/ssh_live.rs` provar bara fallet där programmet saknas. Kör det inte mot en inloggad arbetsmiljö.

## Vad som återstår för målen i [PROJECT.md](PROJECT.md)

| Mål | Belägg på basen | Kvar att visa i Windows |
|---|---|---|
| Starta en tråd | Mappgodkännande och svar i webbläsarprovet | Välja mapp och skicka genom det installerade fönstret |
| Se vad som händer | Verktygssteg och lägen med låtsasagent | Tio kalla och tio varma starter. Mät synligt kvitto och första text var för sig enligt projektplanen |
| Styra och stoppa | Kö, styrning, stopp och fortsättning i `server/tests/threads.rs` | Kontrollera själva arbetet efter stopp. Prova tvångsstopp separat om agenten inte svarar inom åtta sekunder |
| Frågor och beslut | Simulerade frågor, avslag med skäl och behörighet per tråd. Fönsterprovet i #4 godkänner en gång | Verkligt nekad filändring, tillståndets räckvidd och ändrad plan före körning |
| Se vems tur det är | Trådlista och väntetid med provdata | Flera riktiga provtrådar samtidigt och Windows-avisering |
| Fortsätta efter omstart | Proven i #3 och #4. `server/tests/recovery.rs` återläser provtext och bild från en kopierad, stängd databas | Öppen fråga, omstart av Windows, uppgradering och återställning av hela provmiljön |
| Från fråga till pull request | Servern känner igen en PR-adress och status | Hela flödet i ett separat provrepo |
| SSH | Riktig fjärragent genom provserver i #3 | Beslut, stopp och anslutningsavbrott från Windows-fönstret |
| Diktering | Ingen sådan funktion i basen | Hela flödet |

## Senare utkast som inte ingår i basen

På `09c2ad22` kan en köad text försvinna om flytten i historiken avbryts mellan borttagning och insättning.
Ett mottaget meddelande kan också fastna efter omstart. Se [arkitekturgranskningen](architecture-review.md), fynd 1 och 2.
Kontrollera dessa fall igen på den version som ska användas för en hel arbetsdag.

| Separat utkast | Vad som hör till det |
|---|---|
| [#6](https://github.com/KarlssonChristoffer/styr-next/pull/6) och [#13](https://github.com/KarlssonChristoffer/styr-next/pull/13) | Lästa svar i listan, visning av beslut och tangentfokus |
| [#9](https://github.com/KarlssonChristoffer/styr-next/pull/9) | Webbläsarprov av Neka med kvarvarande utkast och Skicka med motivering |
| [#10](https://github.com/KarlssonChristoffer/styr-next/pull/10) och [#14](https://github.com/KarlssonChristoffer/styr-next/pull/14) | Flytt av köade meddelanden vid skrivfel och återställning av meddelanden som fastnat i Skickar |
| [#11](https://github.com/KarlssonChristoffer/styr-next/pull/11) och [#12](https://github.com/KarlssonChristoffer/styr-next/pull/12) | Prov av obesvarad fråga efter omstart och hantering av återtagna meddelanden när arbetet stannar |

## Prova på Windows utan att röra riktiga jobb

### Förbered en separat provmiljö

Använd en redan godkänd **virtuell Windows-dator** som bara används för prov. Där ska det finnas en granskad provversion
med känt commit-id, en egen Windows-profil och inga verkliga jobb, delade arbetsmappar eller ordinarie Styr-data.
Saknas den miljön, markera stegen som **inte provade**. Installera eller uppgradera inget för att följa denna sida.

- Använd en ny tom Git-mapp med en tom startcommit, utan koppling till något riktigt projekt.
  Välj en annan tom mapp för varje fristående prov. Fortsätt i samma mapp och tråd när du provar minne.
- Be provansvarig bekräfta att den lokala lyssnaren är godkänd. Starta bara provversionen med `STYR_HOME` satt till
  en ny privat datamapp utanför projektet och `STYR_PORT` satt till `0` så att Windows väljer en ledig port på `127.0.0.1`.
  Använd samma datamapp vid återstart, även efter omstart av provdatorn. Variablerna ska bara gälla provprocessen.
  `STYR_HOME` skiljer serverdata åt. Fönstrets utkast och agentens inloggning behöver också den separata profilen.
- Riktiga prov använder Claude-planen och kräver godkänd inloggning i provmiljön. Kopiera inga nycklar eller profiler.
  Med `STYR_CLAUDE` satt till en låtsasagent är SSH spärrat. Räkna då bara simulerade resultat.
- Avbryt vid fel dator, oväntade trådar eller åtkomst utanför provmappen. Ändra inga nätverksinställningar.
  Använd varken installationsprogrammet eller ett generellt avslutningskommando. När fönstret stängs fortsätter servern.

### A. Kontrollera vem som bestämmer

Välj **Fråga först** och **I mappen**. Om en regel redan tillåter en åtgärd och frågan uteblir är beslutet **inte provat**.
Ändra inga behörighetsregler för att få fram en fråga.

| Steg | Gör | Godkänt när |
|---|---|---|
| A1 | Välj en ännu inte godkänd provmapp i **Ny tråd**. | Det går att skicka först efter att du godkänt rätt mapp. |
| A2 | Be om enbart filen `nej.txt` och välj **Neka**. | Tråden visar avslaget och Utforskaren visar att filen saknas. |
| A3 | Be om `ja1.txt`, välj **Tillåt en gång** och be sedan om `ja2.txt` på samma sätt. | Första filen skapas och den andra kräver ett nytt beslut. |
| A4 | Om en föreslagen regel gäller bara provfilerna, välj **Tillåt i hela tråden**. Prova en till matchande fil och därefter en ny tråd. | Regeln gäller bara i första tråden. Den nya tråden frågar igen. Neka där. |
| A5 | Välj **Planera först** i en ny tråd. Be om en provfil, invänd mot namnet och godkänn först den ändrade planen. | Inget skapas före **Kör planen** och bara det nya namnet används. |

### B. Styr, stoppa och fortsätt

Be agenten köra ett enda förgrundskommando som skriver ett klockslag per sekund i en ny provfil i högst 90 sekunder.
Kontrollera sökväg och tidsgräns innan du tillåter det en gång. Använd olika filnamn och låt varje körning ta slut före nästa.

1. Skicka *Svara också med päron* medan filen växer. Kontrollera att tillägget köas, arbetet fortsätter och svaret innehåller ordet.
2. Vid nästa körning, välj **Stoppa agenten** efter tio sekunder. Kontrollera både **Du stoppade** och att filen slutar växa
   före tidsgränsen. Fråga i samma tråd vad agenten gjorde.
3. Be agenten minnas *fikonbro*. Starta en ny körning, stäng bara provfönstret och öppna det igen efter tio sekunder.
   Filen ska ha vuxit medan fönstret var stängt. Tråden ska finnas en gång.
4. När provet är avslutat, starta om enbart den virtuella provdatorn. Öppna med samma provdata och fråga efter ordet.
   Kontrollera att agenten svarar *fikonbro* och att historiken finns kvar.
5. Be om en ny fil `sen.txt`. Med frågan obesvarad, starta om enbart provdatorn igen.
   Det gamla beslutet ska vara stängt, filen saknas och tråden visa att arbetet avbröts.
   Detta provar omstart med en fråga öppen. Prova återställning från säkerhetskopia separat på kopierade provdata.

### C. SSH och leverans

- Använd bara en i förväg godkänd, isolerad SSH-provmiljö och en tom provmapp.
  Använd bara den läsande kontrollen av startvägen i [SSH-guiden](STYR-SSH.md). Byt först ut `workshop` mot den godkända provmiljöns SSH-namn.
  Hoppa över installation och inloggningsändringar. Använd aldrig administratörskonto eller tincan direkt.
  Låt agenten visa datornamn, `pwd` och gren. Kontrollera adressen, upprepa A2 och B2 och granska filerna på fjärrsidan.
  Prova minnesordet efter en omstart av den lokala provdatorn.
- För avbrottsprovet behövs en provmiljö som kan bryta **enbart provets SSH-anslutning**. Saknas den, hoppa över steget.
  Låt nätet och alla andra anslutningar vara. Kontrollera att inget försök startar automatiskt och att arbetet inte flyttar till datorn.
  Öppna **Visa felet** om sammanfattningen bara säger att Claude Code stängdes. Kontrollera på fjärrsidan om jobbet fortsätter innan du skickar igen.
- Gå tillbaka till en lokal Git-mapp på Windows för PR-provet. **Egen kopia** finns bara lokalt.
  Prova hela vägen till ett PR-utkast bara med uttryckligt tillstånd i ett separat privat provrepo utan driftsättning eller koppling till verkliga tjänster.
  Välj **Egen kopia**. Kontrollera att utkastet visar rätt gren och ändring och att Styr visar rätt nummer och teststatus. Gör ingen merge.

Anteckna steg, commit, miljö, **godkänt**, **underkänt** eller **inte provat** och vad du såg. Ta aldrig med nycklar,
privata samtal eller hela loggar. Avsluta bara provmiljön när inga provjobb återstår.
