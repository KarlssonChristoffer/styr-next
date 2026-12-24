# Arkitekturgranskning av Styr 0.3.0
<!-- för: Christoffer -->
<!-- covers: shell/src/main.rs, server/src/, server/tests/, app/src/, tests/ -->

Det här är en ögonblicksbild av versionen nedan, och [ARCHITECTURE.md](ARCHITECTURE.md) beskriver hur Styr fungerar i dag.

Granskad version [morning · 7600873](https://github.com/KarlssonChristoffer/styr-next/tree/760087375b56498fad6f2d592d7497c11a2f4c66). Filraderna nedan gäller den versionen.

**Börja med att skydda redan mottagna meddelanden.** Ett nytt fönster kan läsa om serverns historik. Om servern tappar själva raden eller glömmer vem som ska agera hjälper ingen omläsning. Gör de två första ändringarna var för sig före ett längre prov med verkligt arbete.

## Ett meddelande från fönster till återstart

1. Tauri hittar eller startar styrd och ger fönstret anslutningsuppgifterna (`shell/src/main.rs:91–128`). Att stänga fönstret låter servern fortsätta. Vid serverstart låses datamappen och SQLite öppnas (`server/src/main.rs:72–100`).
2. Svelte visar meddelandet direkt i en befintlig tråd. Utkorgen sparar om möjligt text, bilder och ett unikt id inför ett nytt försök. Första meddelandet har en annan väg. Där sparas bara text i väntan på svar och servern skapar tråden separat. Vid osäkerhet behöver användaren kontrollera om tråden finns. Behåll varningen i [Drift](DRIFT.md) (`app/src/lib/styr.svelte.ts:275–319`, `outbox.ts`, `server/src/api.rs:216–221`).
3. HTTP-anropet går genom API:t. Under trådens lås sparas id, bilder och meddelande tillsammans. Servern skickar sedan en numrerad uppdatering och lägger meddelandet i motorns kö. Ett kvitto från Styr betyder att Styr har tagit emot meddelandet. Först motorns `started` ger status läst (`server/src/store.rs:107–120`, `threads.rs:436–492,850–888`).
4. Servern kontrollerar mappens godkännande före motorstart. Claude Code körs lokalt eller via vanlig SSH och får sparat sessions-id vid fortsättning. Motorn äger sitt samtalsminne och sina behörighetsregler. Servern gör om strömmen till text, verktyg och frågor. Fönstret tar emot ändringar via WebSocket och grupperar trådar efter vems tur det är (`server/src/claude.rs:81–168`, `threads.rs:402–434,891–985,1082–1120`, `app/src/lib/words.ts:213–236`).
5. Stopp begär avbrott och kan avbryta väntande meddelanden. Efter åtta sekunder försöker servern avsluta processen. Vid motorfel avslutas turen. Vid serveromstart stängs öppna frågor i trådar märkta som aktiva och användaren får själv fortsätta. Senaste strömmade texten kan saknas sedan sista sparningen. Om Claude saknar samtalet finns historiken kvar i Styr men nästa fråga kan börja utan minne (`server/src/threads.rs:126–147,553–601,955–985,1187–1211`). Att SSH-processen avslutats bevisar inte att varje fjärrjobb stannat.

## Prioriterade fynd

### 1 · Ett meddelande kan försvinna när det flyttas

När agenten läser ett köat tillägg eller en tur tar slut flyttar `move_down` raden i historiken. Först raderas den, sedan skapas en ny. Varje steg sparas separat. Vid avbrott däremellan finns mottagningskvittot kvar. Ett nytt försök med samma id räknas därför som en dubblett trots att texten saknas. Ett skrivfel kan också ge fönstret en ny rad med id 0 eftersom `saved` bara skriver felet till standardfel. Skalet kopplar bort den utskriften (`server/src/threads.rs:119–123,227–255,859–867,1155–1165`, `store.rs:61–79,107–120`, `shell/src/main.rs:100–103`).

**Ändra** genom att flytta raden i en enda SQLite-transaktion. Uppdatera minnet och meddela fönstret efter lyckad lagring. Behåll originalet och visa ett sparfel om det misslyckas.

**Godkänt när** ett framtvingat fel vid den nya insättningen följt av omstart ger exakt en rad med samma text, id för meddelandet och läsbar bild. Ingen borttagning ska ha visats. Prova både vid läsning och vid avslutad tur.

### 2 · Ett sparat meddelande kan fastna i läget ”skickar” efter omstart

`take_message` sparar innan tråden markeras som arbetande. Dessutom kan `end_turn` lämna en köad rad till nästa tur medan tråden blir ledig. Vid omstart granskar `Threads::new` bara arbetande trådar och trådar som väntar på användaren. En ledig tråd kan då sakna varning och knappen **Skicka nu** (`server/src/threads.rs:126–147,445–490,1133–1179,1351–1362`, `app/src/parts/Transcript.svelte:167–172`).

**Ändra** genom att vid start även hitta trådar med kvarvarande `sending` eller `queued`. Visa att läsningen är obekräftad och låt användaren välja hur arbetet fortsätter. Automatisk omsändning kan upprepa arbete.

**Godkänt när** både avbrott direkt efter lagring och omstart mellan två turer ger en synlig tråd under Min tur, en återställbar rad per meddelande och ingen automatisk motorstart. Starta om två gånger för att upptäcka dubbla varningar.

### 3 · Återtagning kan förlora text när svaret uteblir

Servern tar bort raden innan fönstret får sitt svar. Fönstret återställer utkastet först efter ett lyckat svar. Om fönstret stängs eller kontakten bryts däremellan kan texten saknas på båda ställena. Provet i `tests/window.test.cjs` täcker trådbyte med bekräftelse. Här uteblir bekräftelsen (`server/src/threads.rs:495–525,869–877`, `app/src/parts/Thread.svelte:43–50`, `app/src/lib/drafts.svelte.ts`).

**Ändra** genom att spara ett tillfälligt underlag för återtagning före anropet. Stäm av mot rätt tråd och meddelande-id vid nästa kontakt. Vid utrymmesbrist ska originalet ligga kvar.

**Godkänt när** ett borttappat svar efter borttagning följt av nytt fönster återger text och bild en gång i rätt tråd utan att skriva över ett nyare utkast. Om agenten hann läsa raden ska den finnas kvar i historiken utan en extra kopia i utkastet.

### 4 · Listan och den öppna tråden kan säga olika saker efter återanslutning

En pågående hämtning överlever när WebSocket stängs. Efter nästa anslutning kan samma tråd därför hoppa över sin nya hämtning. Ett äldre svar kan fylla fönstret medan listan redan visar en ny fråga. Vid uppspelning av köade ändringar ignoreras dessutom beskedet om saknade nummer. Numreringen börjar om vid serverstart (`app/src/lib/styr.svelte.ts:72–110,194–203,218–231`, `talk.ts:10–14`, `server/src/threads.rs:74,178–185`).

**Ändra** genom att knyta pågående läsningar och köer till aktuell anslutning. Släpp gamla svar och läs om vid kvarstående lucka även under återspelning.

**Godkänt när** ett fördröjt svar från före omstarten får komma sist utan att ersätta den nya frågan. Prova även en lucka under hämtningen utan fler händelser efteråt. Listan och tråden ska visa samma väntande fråga utan manuell omladdning.

### 5 · Ett svar på en fråga kan se levererat ut trots bruten kontakt med motorn

`Proc::send` lägger svaret i en obegränsad kö. Skrivaren slutar vid skrivfel. `answer` stänger frågan direkt och förlitar sig på att processen snart avslutas vid fel. En process som lever kvar med stängd inmatning kan lämna användaren utan synlig fråga eller förklaring (`server/src/claude.rs:40–44,128–165`, `threads.rs:625–661`).

**Ändra** genom att rapportera stängd kö och skrivfel till samma felhantering som motorbortfall. Skilj användarens beslut från bekräftad leverans. Upprepa aldrig ett godkännande automatiskt.

**Godkänt när** en provmotor som stänger sin inmatning efter en fråga men fortsätter köra ger ett synligt fel vid svar, även om utmatningen hålls öppen. Nästa motor får inget gammalt godkännande.

### 6 · Mät väntan vid sökning innan historiken byggs om

Alla trådar delar en låst SQLite-anslutning. Sökning går igenom historiken under låset. En trådläsning hämtar alla rader och fönstret grupperar dem innan det väljer de senaste 120. Även tidigare öppnade trådar ligger kvar i minnet. Det kan fördröja sparande och visning under ett långt pass. Ingen sådan fördröjning har uppmätts här (`server/src/store.rs:9–30,47–59,82–99`, `threads.rs:206–215`, `app/src/parts/Transcript.svelte:19–42`, `app/src/lib/styr.svelte.ts:105,225,250`).

**Prova först** med en strömmande provagent, 10 000 historikrader och upprepade sökningar utan träff. Mät tio skickningar med och utan sökning på samma dator. Redovisa median och långsammaste tid till synlig bekräftelse respektive första agentsvar. Prova också byte mellan tjugo trådar. Föreslagen gräns för direkt återkoppling är 100 ms till synligt eget meddelande i alla tio försök. Om databasväntan dominerar, isolera sökläsningen först. Om fönstret dominerar, begränsa hur mycket historik det behåller.

## Vad som bör förbli enkelt

Behåll ett tunt Tauri-skal, en server, SQLite och direktkontakt med Claude Code enligt [projektmålet](PROJECT.md) och [arkitekturen](ARCHITECTURE.md). Svelte äger utkast och visning. Servern avgör vad som sparats och vilken fråga som är öppen. Claude avgör behörigheter. SSH ska bara bära samma protokoll till en uttryckligen godkänd adress. Ingen ny köserver, agentplattform eller egen regelmotor behövs.

Den tydligaste gränsen att vårda i `server/src/threads.rs` är mellan turens livscykel och uppföljningen av Git och GitHub (`follow_checks`, `look_at_git`, `checks`). Låt Git och gh vara frivillig information efter turen. Vid nästa ändring där kan avläsningen flyttas ut medan trådens lås och uppdateringar stannar kvar. Prova utan gh och med långsamt Git. Ett färdigt svar och nästa fråga ska fungera ändå. Låt statistik, maskinhantering och en egen PR-vy vänta.

## Belägg och återstående prov

Jag körde den granskade Rust-koden direkt mot en ny SQLite-fil utan nätverkslyssnare. Jag skapade en ledig provtråd, sparade en användarrad med `Store::take_message` och öppnade filen på nytt med `Threads::new`. Resultatet var `Idle, unsent=0, status=sending, engine=false`. Jag raderade därefter raden med `Store::delete_item` och försökte ta emot samma id igen. Resultatet blev `inserted=false, rows=0`. Det återskapar lagringstillstånden i fynd 1 och 2. Jag avbröt ingen verklig process. Fynd 3–5 följer av kodläsning och behöver egna felprov.

Paketkontrollen, appens typkontroll, 27 apptester, 16 bibliotekstester, två tester av lagrade SSH-adresser och godkännanden samt Clippy för alla styrd-mål gick igenom. SSH-testerna använder ingen fjärranslutning. De befintliga proven i `server/tests/threads.rs` täcker bland annat dubbletter, stopp, omstart och avstämning av historik. De kräver lokala portar och kördes inte här.

**Kontroll inför en hel arbetsdag** i en separat provmapp med godkänd testmiljö. Låt en agent arbeta, köa ett tillägg, neka en ofarlig provåtgärd och kontrollera att den uteblir. Stäng och öppna fönstret. Arbetet ska fortsätta. Starta sedan om provservern under en fråga. Den gamla frågan ska vara stängd, olästa tillägg möjliga att återställa och nästa steg tydligt. Kontrollera efter datoromstart att samma arbetskopia och testord finns kvar. Avsluta med en riktig uppgift till PR och tidsproven i [första arbetsveckan](PROJECT.md#första-arbetsveckan). Installerat fönster, verklig agent, webbläsare, fjärrkörning och heldagsprestanda har inte verifierats i denna granskning.
