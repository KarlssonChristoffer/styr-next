# Säkerhet och leverans i 0.3.0
<!-- för: Christoffer -->
<!-- covers: .github/workflows/styr.yml, tests/delivery.test.mjs, server/tests/recovery.rs, server/src/api.rs, server/src/main.rs, server/src/ssh.rs, server/src/threads.rs, server/src/claude.rs, app/src/lib/native.ts, app/src/lib/outbox.ts, app/src/lib/drafts.svelte.ts -->

## Innan du delar ett fel

Läs igenom texten först. Styr sparar inte längre det agenten skriver i sin felutskrift. Tråden visar en känd orsak, eller slutkoden och hur du ser resten själv. Vid första starten tas även sådan text bort som äldre versioner har sparat i databasen. Äldre säkerhetskopior ändras inte. Fel som Claude Code själv lämnar som svar, och det som kommandon skriver ut, hör till samtalet och sparas som förut.

## Åtgärdat efter granskningen av 9446361
<!-- covers: server/tests/security.rs, server/tests/pull_requests.rs, server/src/private.rs, server/src/repository.rs -->

Reglerna och deras gränser står i ARCHITECTURE.md under "What one agent can do to the others" och "Who can read the history".

- **Utskrift som kunde stoppa servern.** serde_json är uppdaterat till 1.0.157, som rättar RUSTSEC-2026-0650. Långa, djupa och ofärdiga utskrifter har dessutom fått gränser. Bara den egna tråden avslutas, och den säger varför.
- **Felutskrift i historiken.** Den lämnar inte längre `claude.rs`.
- **Adress till pull request.** Den måste finnas bland projektets egna fjärradresser i Git innan den visas som trådens egen eller lämnas till `gh`.
- **Andra användare på datorn.** På Unix är historiken bara läsbar för dig. På Windows sätter Styr inga egna rättigheter. Lägg `STYR_HOME` under din egen användarmapp.
- **Återtagna meddelanden.** Bilderna tas bort tillsammans med meddelandet. Det är inget bevis för att varje byte är borta från disken eller säkerhetskopiorna.

## Förslag: kontroll av kända Rust-problem
<!-- covers: .github/workflows/styr.yml -->

Inget är tillagt. Ett nytt verktyg i arbetsflödet är Christoffers beslut. I dag kontrolleras bara npm-paketen, så en ny varning om ett Rust-paket upptäcks inte av sig själv.

**Rekommendation:** ett eget jobb med `cargo audit --file Cargo.lock` från RustSec, installerat med `cargo install cargo-audit --locked --version <vald version>`. Det läser bara låsfilen och varningsdatabasen, bygger inget av projektet och behöver bara läsbehörighet. Kör det vid ändringar och en gång i veckan, eftersom en varning kan komma utan att koden ändras. Låt en känd sårbarhet stoppa leveransen, men låt varningar om övergivna paket bara synas. Tauri har flera sådana paket på Linux som inte följer med till Windows. Ett undantag ska ha varningens nummer och en orsak i en incheckad fil.

`cargo deny` är alternativet om även licenser och källor ska kontrolleras. Det kräver mer inställning. Dependabots varningar på GitHub kräver inget verktyg i arbetsflödet men stoppar ingen leverans.

## Vad som kontrollerades

- [GitHub-körningen för 7600873](https://github.com/KarlssonChristoffer/styr-next/actions/runs/51485351068) klarade fem jobb. Linux och Windows körde Clippy och servertester. Linux kontrollerade även formatering. macOS körde servertester separat. Fönsterjobbet körde pakettest, typkontroll, tester, bygge och granskning av npm-paket i drift. Windows byggde och laddade upp installationspaketet. Kontrollera macOS separat även när paketet finns.
- Arbetsflödet låser åtgärdernas versioner med hela commit-id:n, använder läsbehörighet för innehåll och lämnar inte kvar Git-inloggningen efter hämtning. Den här grenen tar också med byggverktygen i npm-granskningen. Lokalt rapporterade den noll kända problem vid provet. Granskningen sker efter bygget och spärrar paketering vid hög eller kritisk nivå. Den täcker inte Rust-paketen. Ingen separat kontroll mot kända Rust-problem, webbläsarkörning eller installation ingår i arbetsflödet.
- Servern lyssnar på 127.0.0.1. Koden kontrollerar värd och angivet webbläsarursprung. Hälsokontrollen visar versionen utan nyckel. API kräver nyckel och WebSocket väntar högst fem sekunder på den innan prenumerationen kan börja. Basens servertester omfattar fel nyckel, fel värd och främmande webbsida. Inga lokala portar öppnades för granskningen.
- SSH kräver känd värdnyckel och exakt godkänd adress. Vidarebefordran av portar, X11 och SSH-agent stängs av. Kontrollera målet på nytt om ett alias eller en länk bytt mål. Lokala godkännanden omfattar undermappar. Trådens tillåtelseregler begränsas till sessionen. Detta granskades i koden och med enhetstester. Ingen fjärragent startades.
- Webbläsarprovet i utvecklingsläge sparar anslutningen i flikens sessionslagring och tar bort nyckeln ur adressfältet. Utkast och obekräftade meddelanden kan ligga kvar lokalt. Skydda hela datamappen och kopiorna. Rättigheterna på Unix beskrivs ovan. Windows-behörigheter på din dator har inte kontrollerats.

## Fönstrets skydd efter 0.3.0

- Nyckeln skickas bara till en server som programmet nyss har hittat. Annars väntar fönstret och frågar igen. Det du har skrivit ligger kvar.
- En begäran visar allt som ett ja godkänner, även osynliga tecken, och säger till när det finns mer att läsa.
- En länk som ser ut som en annan adress visar vart den leder. Ett svar kan inte rita rutor över fönstret eller hämta bilder utifrån.

Reglerna och det som återstår står i [arkitekturen](ARCHITECTURE.md#what-the-window-may-trust). Proven är körda i Chromium, Firefox och WebKit på Linux med påhittade data. Det installerade Windows-fönstret och viloläge på en riktig dator återstår.

## Återställningsprov

Följ [driftguiden](DRIFT.md#återställning) för riktiga data. Kör `cargo test --locked -p styrd --test recovery` för ett separat prov. Testet stänger databasen, kopierar mappen två gånger och läser den återställda kopian med Styrs egen kod. Det jämför trådens id, meddelandet, bilagans typ och byte. Bilagan är provdata och visas inte i ett fönster.

I ett separat Windows-prov läste 0.2.0 (`b981288`) en ny kopia av säkerhetskopian från 0.3.0 (`7600873`). Samma jämförelser gick igenom. Versionsprovet kördes en gång utanför CI. Det säger inget om installation, skrivning med äldre version, pågående jobb, återupptagen agent, nyckelfiler eller återställning efter strömavbrott.
