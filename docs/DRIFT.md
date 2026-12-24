# Drift och säkerhet
<!-- för: Christoffer -->
<!-- covers: server/src/main.rs, server/src/ssh.rs, server/src/api.rs, shell/src/main.rs, shell/installer.nsh, app/src/lib/outbox.ts, .github/workflows/styr.yml -->

## Var arbetet körs

| Plats | Vad som gäller |
|---|---|
| PC | Kör lokala Windows-jobb här. Välj en mapp med rätt agentregler. Styr använder den lokala inloggningen i Claude Code. |
| workshop | För projekt i arbetsmiljön. Ange exempelvis `ssh://workshop/home/dev/projects/projekt`. Kontrollera först att projektet finns och att `claude` fungerar i en vanlig icke-interaktiv SSH-session. |
| tincan | Använd inte som direkt Styr-mål. Värden kräver sitt eget startskript. Styr använder kommandot `claude` på fjärrdatorn. |
| Countersign | Agenten lämnar ett administratörsjobb med förklaring via handover. Läs och besluta i review med separat administratörskonto. Ett ja i Styr gäller bara agentens fråga. |

Vid kontrollen 24 december gick det att nå workshop och köra devkits check. Claude-appens egna filer fanns där men inget vanligt `claude` i den sökväg Styr använder. Peka aldrig på en viss versionsfil i appens cache. Först när en stabil startväg finns kan [fjärrprovet](STYR-SSH.md#prova) godkännas.

## Vad som kan läsas

Servern lyssnar på 127.0.0.1, normalt port 7979. Hälsokontrollen visar versionen. API och WebSocket kräver den lokala nyckeln. Lämna aldrig ut nyckeln, en utvecklingslänk med nyckel eller hela felloggar. Processer under samma användarkonto kan läsa kontots filer.

Historik och bilder finns lokalt i SQLite. Utkast och obekräftade meddelanden kan också finnas i fönstrets lokala lagring. De är inte ett nyckelvalv. SSH skickar text och bilagor till vald dator. Fel dator kan alltså få privat material även om SSH fungerar perfekt. Kontrollera dator och mapp i rubriken.

Vid avbrott under första meddelandet återställs texten. Se efter om tråden redan finns innan du skickar igen. Första meddelandets bilagor kan behöva bifogas igen. I en befintlig tråd använder Försök igen samma meddelande-id. Vid utrymmesvarning ska fönstret vara öppet tills du fått kvitto.

## Återställning

1. Låt aktiva jobb avslutas. Stäng först fönstret för den version du ska säkerhetskopiera. Kör sedan samma programs `--quit` och kontrollera att rätt server har stannat innan du kopierar filer.
   Med `STYR_HOME` satt måste du använda exakt samma datamapp även för `--quit`. Då avslutas bara den mappens server. Ett öppet fönster kan starta servern igen.
   Kör aldrig `--quit` utan `STYR_HOME` för en separat provkopia. Det kan stänga ordinarie Styr.
2. Kopiera hela datamappen `%USERPROFILE%\.styr` eller mappen från STYR_HOME till privat lagring med samma åtkomstskydd. Bevara SQLite-filerna tillsammans. Kopian innehåller en lokal nyckel. Fönstrets utkast och fjärrdatorns arbetsfiler ingår inte.
3. Behåll föregående installationsfil. Vid fel, stoppa servern och spara även den nya mappen separat. Prova föregående version med en kopia av säkerhetskopian i en avskild miljö innan du återgår till den. Jämför sista meddelandet och bilderna. Återställning är ännu inte verifierad på din dator.

## Vad som granskar en ändring

GitHub Actions testar fönstret och servern, granskar npm-paket inklusive byggverktyg och bygger Windows-paketet. macOS testar servern separat. Ett installerarpaket betyder inte att den körningen är helt godkänd. Kontrollera samtliga jobb på aktuell commit. Inget publiceras automatiskt. Se [granskningen av leverans, feltexter och återställning](security-review.md).

Devkits check körs separat. För den gemensamma granskningen behövs stöd för Rust i vald testmiljö, en provkörning enligt fixer, en godkänd ändring i pipeline och fixer samt din avgränsade GitHub-behörighet. Se [anslutningsguiden](https://github.com/KarlssonChristoffer/devkit/tree/main/templates/checks). Inga nycklar ska in i Styr. GitHub tillåter inte tekniskt grenskydd för det privata repot på den nuvarande planen. Ditt godkännande kontrolleras därför av den som hanterar ändringen.

## 0.3.0 på Windows
<!-- covers: server/src/trust.rs, server/src/store.rs, app/src/parts/NewThread.svelte, shell/src/main.rs, shell/capabilities/window.json -->

- I en ny lokal mapp frågar Styr om du litar på den, om den inte redan är godkänd i Styr eller Claude Code. Ett lokalt ja gäller också underliggande mappar. Kontrollera därför hela sökvägen. Inställningar i projektet kan köra program vid start.
- Välj **Egen kopia** i rotmappen för ett lokalt Git-projekt med minst en sparad version för att låta Claude Code skapa en arbetskopia på en egen gren när du skickar. Den börjar från incheckad kod. Spara egna ändringar först. Nästa meddelande fortsätter i kopian.
- Klicka på en lokal mapp för att öppna den i Utforskaren. Fjärrmappar visas som text. Ett godkännande av mappen ger inga administratörsrättigheter.
- Vid uppgradering från 0.2.0 behöver du avsluta den gamla servern med den gamla installationens `--quit` innan du byter version. Stäng fönstret först. Kontrollera att styrd inte längre körs och följ återställningsguiden ovan. Från 0.3.0 låser servern datamappen medan den används.

## Återtagna meddelanden

Byter du tråd medan en återtagning pågår läggs meddelandet i ursprungstrådens utkast när servern bekräftar. Text som redan fanns där ska finnas kvar. Bilder i utkast finns bara kvar medan fönstret är öppet. En fråga från en avslutad agent kan inte godkännas i efterhand.
