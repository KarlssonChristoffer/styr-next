# Säkerhet och leverans i 0.3.0
<!-- för: Christoffer -->
<!-- covers: .github/workflows/styr.yml, tests/delivery.test.mjs, server/tests/recovery.rs, server/src/api.rs, server/src/main.rs, server/src/ssh.rs, server/src/threads.rs, server/src/claude.rs, app/src/lib/native.ts, app/src/lib/outbox.ts, app/src/lib/drafts.svelte.ts -->

## Innan du delar ett fel

Läs igenom feltexten först. Om agenten avslutas oväntat under arbete kan delar av dess felutskrift sparas i tråden och följa med i säkerhetskopian. I 7600873 tar `claude.rs` raderna 137–163 emot de sista 12 raderna. `threads.rs` raderna 1187–1207 kortar texten till 800 tecken och raderna 1151–1152 sparar även en kortare sammanfattning. Längdgränsen maskerar inga uppgifter. Detta är en kodobservation. Ingen verklig nyckel har observerats.

**Rekommendation för produktkoden** är att spara ett begripligt standardfel och slutkoden vid okända fel. Prova med en påhittad markör i testagentens felutskrift och kontrollera att den saknas i både tråden och historiken efter omstart.

## Vad som kontrollerades

- [GitHub-körningen för 7600873](https://github.com/KarlssonChristoffer/styr-next/actions/runs/51485351068) klarade fem jobb. Linux och Windows körde Clippy och servertester. Linux kontrollerade även formatering. macOS körde servertester separat. Fönsterjobbet körde pakettest, typkontroll, tester, bygge och granskning av npm-paket i drift. Windows byggde och laddade upp installationspaketet. Kontrollera macOS separat även när paketet finns.
- Arbetsflödet låser åtgärdernas versioner med hela commit-id:n, använder läsbehörighet för innehåll och lämnar inte kvar Git-inloggningen efter hämtning. Den här grenen tar också med byggverktygen i npm-granskningen. Lokalt rapporterade den noll kända problem vid provet. Granskningen sker efter bygget och spärrar paketering vid hög eller kritisk nivå. Den täcker inte Rust-paketen. Ingen separat kontroll mot kända Rust-problem, webbläsarkörning eller installation ingår i arbetsflödet.
- Servern lyssnar på 127.0.0.1. Koden kontrollerar värd och angivet webbläsarursprung. Hälsokontrollen visar versionen utan nyckel. API kräver nyckel och WebSocket väntar högst fem sekunder på den innan prenumerationen kan börja. Basens servertester omfattar fel nyckel, fel värd och främmande webbsida. Inga lokala portar öppnades för granskningen.
- SSH kräver känd värdnyckel och exakt godkänd adress. Vidarebefordran av portar, X11 och SSH-agent stängs av. Kontrollera målet på nytt om ett alias eller en länk bytt mål. Lokala godkännanden omfattar undermappar. Trådens tillåtelseregler begränsas till sessionen. Detta granskades i koden och med enhetstester. Ingen fjärragent startades.
- Webbläsarprovet i utvecklingsläge sparar anslutningen i flikens sessionslagring och tar bort nyckeln ur adressfältet. Utkast och obekräftade meddelanden kan ligga kvar lokalt. Skydda hela datamappen och kopiorna. På Unix får en nyskapad nyckelfil läge 0600. Befintliga filrättigheter och Windows-behörigheter på din dator har inte kontrollerats.

## Fönstrets skydd efter 0.3.0

- Nyckeln skickas bara till en server som programmet nyss har hittat. Annars väntar fönstret och frågar igen. Det du har skrivit ligger kvar.
- En begäran visar allt som ett ja godkänner, även osynliga tecken, och säger till när det finns mer att läsa.
- En länk som ser ut som en annan adress visar vart den leder. Ett svar kan inte rita rutor över fönstret eller hämta bilder utifrån.

Reglerna och det som återstår står i [arkitekturen](ARCHITECTURE.md#what-the-window-may-trust). Proven är körda i Chromium på Linux med påhittade data. Firefox, WebKit, det installerade Windows-fönstret och viloläge på en riktig dator återstår.

## Återställningsprov

Följ [driftguiden](DRIFT.md#återställning) för riktiga data. Kör `cargo test --locked -p styrd --test recovery` för ett separat prov. Testet stänger databasen, kopierar mappen två gånger och läser den återställda kopian med Styrs egen kod. Det jämför trådens id, meddelandet, bilagans typ och byte. Bilagan är provdata och visas inte i ett fönster.

I ett separat Windows-prov läste 0.2.0 (`b981288`) en ny kopia av säkerhetskopian från 0.3.0 (`7600873`). Samma jämförelser gick igenom. Versionsprovet kördes en gång utanför CI. Det säger inget om installation, skrivning med äldre version, pågående jobb, återupptagen agent, nyckelfiler eller återställning efter strömavbrott.
