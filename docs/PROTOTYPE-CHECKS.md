# Vad som är bevisat i prototypen, och vad du själv behöver prova
<!-- för: Christoffer -->
<!-- covers: docs/PROJECT.md, server/tests/, server/src/threads.rs, server/src/claude.rs, server/src/ssh.rs, app/src/lib/, app/src/parts/, tests/, .github/workflows/styr.yml -->

Gäller commit `09c2ad22`, kontrollerad 2026-12-24. **Inget mål i [PROJECT.md](PROJECT.md) är färdigbevisat.** Servern är väl provad med en
låtsasagent. Det som saknas är det installerade fönstret på din dator, tillsammans med en riktig agent.

## Tre sorters bevis

| Ord | Betyder |
|---|---|
| **Simulerat** | Automatiskt test med låtsasagenten `server/src/bin/fake_claude.rs`, påhittade serversvar eller ren kodlogik. Visar att Styr gör rätt om Claude Code beter sig som vi tror. |
| **Verkligt** | Riktig Claude Code eller riktig SSH har använts. Uppgifterna kommer från texten i [PR 3](https://github.com/KarlssonChristoffer/styr-next/pull/3). Jag har inte upprepat körningarna, och inga loggar finns i repot. |
| **Saknas** | Jag har inte hittat något test eller någon redovisad körning. |

**Det här har kört på `09c2ad22`:** [GitHub-körningen](https://github.com/KarlssonChristoffer/styr-next/actions/runs/51549502013) har 47 godkända
servertester vardera på Windows, Linux och macOS, och 46 godkända apptester. Allt det är simulerat. Tre tester hoppas över där: de två med riktig
agent eller riktig SSH, och en hastighetsmätning. De verkliga körningarna gjordes på `6e377c2`. Serverkoden är densamma, men fönstret har ändrats sedan dess.

Jobbet som bygger Windows-paketet var inte klart vid kontrollen. Se att alla fem jobb är gröna innan du installerar.

Webbläsarprovet `tests/window.test.cjs` körs inte på GitHub. PR 4 uppger att det gick igenom i tre webbläsare på `09c2ad22`, med påhittade serversvar.

## Målen ett för ett

Testnamn utan filnamn finns i `server/tests/threads.rs`.

| Mål i PROJECT.md | Simulerat | Verkligt | Saknas |
|---|---|---|---|
| Starta en tråd | `a_message_gets_an_answer_and_a_second_one_keeps_the_same_talk`, `no_agent_starts_in_a_folder_the_user_has_not_said_yes_to` | Riktig agent startad genom serverkoden på Windows, utan fönster | Välja mapp, skriva och skicka i det installerade fönstret |
| Se direkt vad som händer | `tools_show_what_they_did`, `reading_and_listening_add_up_to_the_same_thread` och `app/src/lib/words.test.ts` | Hela svar på 3,7 och 3,8 s. Tiden till första text redovisas inte. | Tiomätningen i PROJECT.md. Att lägena stämmer med en riktig agent. |
| Styra och stoppa | `a_message_in_the_middle_steers_without_stopping`, `stop_stops_and_the_thread_goes_on_after`, `stop_gives_back_what_was_not_read` | Inget | Att ett riktigt kommando dör vid stopp. Tvångsstoppet efter åtta sekunder. |
| Frågor, godkänna, neka, plan | `a_question_waits_for_the_answer`, `a_no_carries_the_reason`, `yes_for_the_thread_never_reaches_the_users_settings`. Webbläsarprovet trycker bara på Tillåt en gång. | Inget | Att en nekad åtgärd verkligen uteblir. Att godkänna eller ändra en plan: testet öppnar en plan men stoppar den. |
| Se vems tur det är | `the_list_says_what_is_wanted_and_the_clock_leaves_out_the_wait` och `app/src/lib/words.test.ts` | Inget | Flera riktiga trådar samtidigt, och Windows-aviseringen |
| Fortsätta efter omstart | `a_restart_keeps_everything_and_goes_on_with_the_same_talk`, `a_restart_counts_what_was_never_read` | `server/tests/live.rs`: samma arbetskopia och minnesord efter att motorn och databasen öppnats på nytt | Omstart av installerade Styr och av datorn. Omstart medan en fråga är öppen. |
| Från fråga till PR på Windows | Bara igenkänning av PR-adress och teststatus, i `server/src/threads.rs` | Inget | Hela kedjan |
| Trådar över SSH | `server/tests/ssh.rs` och enhetstesterna i `server/src/ssh.rs`. Ingen anslutning görs. | Två rätta svar med samma sessions-id över en serveromstart. Tydligt fel utan dubblett när Claude saknades, samma fall som i `server/tests/ssh_live.rs`. | Neka, stoppa och tappad anslutning över SSH. SSH från det installerade fönstret. Den lyckade körningen har inget sparat test. |
| Diktering | Inget | Inget | Funktionen finns inte i koden |

## Kända svagheter att ha i åtanke

1. **Ett köat meddelande kan försvinna vid en krasch.** `move_down` i `server/src/threads.rs` tar först bort raden och sparar den sedan på nytt,
   i två steg. Dör servern däremellan är texten borta. Det är fynd 1 i [arkitekturgranskningen](architecture-review.md), och koden är oförändrad.
2. **Ett sparat meddelande kan bli liggande utan varning efter omstart.** Fynd 2 i samma granskning, också oförändrat.
3. **SSH-fel visas med fel råd.** Servern skriver att du ska kontrollera om jobbet redan körs på fjärrdatorn. Fönstret visar i stället
   "Claude Code stängdes mitt i arbetet. Tråden är kvar och kan fortsätta." Varningen ligger under **Visa felet**. Jag körde
   `app/src/lib/words.ts` med fyra av serverns SSH-fel och fick samma text varje gång. Inget test täcker det.
4. **Enstaka tester har varit ostadiga.** PR 3 nämner fyra servertester på Windows och PR 4 tre apptester som föll en gång och sedan gick igenom.

## Prova på Windows

Räkna med att proven använder din Claude-plan. Stanna vid första **Underkänt** i del A–C och anteckna vad du såg.

**Förbered**

- Följ [Prova på Windows](../README.md#prova-på-windows) och välj paketet från körningen ovan. [Säkerhetskopiera först](DRIFT.md#återställning).
  Har du 0.2.0 behöver den avslutas enligt [driftguiden](DRIFT.md#030-på-windows).
- Skapa en tom mapp, till exempel `styr-prov`, med `git init` och en första commit. Använd inget riktigt projekt i del A–D.
- Välj **Fråga först** i menyn för hur fritt agenten arbetar, och **I mappen**. Frågar agenten ändå inte i ett steg kan dina egna regler
  i Claude Code redan tillåta åtgärden. Då är steget **inte provat**, inte godkänt.

### A. Godkännanden

| | Gör | Godkänt när |
|---|---|---|
| A1 | Välj provmappen i **Ny tråd**. | Styr frågar om du litar på mappen, och det går inte att skicka förrän du sagt ja. Kommer ingen fråga är mappen redan godkänd: välj en annan plats. |
| A2 | Skriv: *Skapa nej.txt med texten nej. Får du nej, gör inget annat.* Välj **Neka**. | Tråden visar att du nekade. `nej.txt` finns **inte** i Utforskaren. |
| A3 | Be om `ja1.txt` och välj **Tillåt en gång**. Be sedan om `ja2.txt`. | `ja1.txt` finns. Styr **frågar igen** om `ja2.txt`. |
| A4 | Välj **Tillåt i hela tråden** för `ja2.txt`. Be om `ja3.txt`. Be sedan om `ja4.txt` i en **ny** tråd. | `ja3.txt` skapas utan fråga. Den nya tråden frågar. Ingen `.claude\settings.local.json` har skapats i provmappen. |
| A5 | Välj **Planera först** i en ny tråd och be om en liten ändring. Skriv en invändning mot planen. Välj sedan **Kör planen**. | Inget ändras i mappen före **Kör planen**. Den nya planen tar hänsyn till det du skrev. |

### B. Avbrott

Använd det här uppdraget: *Kör ett enda kommando i förgrunden som lägger till klockslaget i puls.txt varje sekund i 90 sekunder.*
Välj **Tillåt en gång**. Filen visar om arbetet lever, oavsett vad fönstret säger.

| | Gör | Godkänt när |
|---|---|---|
| B1 | Skriv *Svara också med ordet päron* medan kommandot går. | Meddelandet står som köat. `puls.txt` fortsätter växa. Svaret innehåller päron. |
| B2 | Starta uppdraget igen. Tryck **Stoppa agenten** efter tio sekunder. | Tråden visar **Du stoppade** inom ungefär tio sekunder. `puls.txt` **slutar växa**. |
| B3 | Skriv *Vad gjorde du nyss?* i samma tråd. | Agenten svarar och minns uppdraget. |

### C. Omstart

`styr.exe` nedan ligger i installationsmappen. Kommandot stänger både fönstret och servern.

| | Gör | Godkänt när |
|---|---|---|
| C1 | Be agenten minnas ordet *fikonbro*. Starta puls-uppdraget. Stäng fönstret, vänta tio sekunder och öppna igen. | `puls.txt` växte medan fönstret var stängt. Tråden finns en gång och visar rätt läge. |
| C2 | Starta uppdraget igen. Kör `styr.exe --quit` medan det går. Öppna Styr. | `puls.txt` slutade växa. Tråden säger att Styr startade om mitt i arbetet. |
| C3 | Fråga vilket ord agenten skulle minnas. | Svaret är fikonbro, i samma tråd. |
| C4 | Be om `sen.txt`. Kör `styr.exe --quit` när frågan syns, **utan** att svara. Öppna Styr. | Frågan går inte längre att godkänna. `sen.txt` finns inte. Tråden ligger under **Väntar på dig**. |
| C5 | Starta om **datorn**. Öppna Styr och fråga efter ordet igen. | Alla trådar finns kvar, och svaret är fikonbro. |

### D. SSH

Gör först [kontrollen av startvägen](STYR-SSH.md#kontrollera-startvägen-i-workshop) och skapa en
[tom provmapp](STYR-SSH.md#prova-utan-att-röra-ett-pågående-jobb) där. Använd inte administratörskontot. Ha en vanlig terminal öppen mot
samma provmapp, så att du ser filerna utan Styr. PR 3 uppger att Claude Code nu är installerat i workshop. PROJECT.md och DRIFT.md säger ännu motsatsen.

| | Gör | Godkänt när |
|---|---|---|
| D1 | Välj **Mapp via SSH** och skriv hela adressen. | Styr frågar om just den adressen, även om en annan mapp på datorn redan är godkänd. |
| D2 | Be agenten visa datornamn och `pwd`, och minnas *fikonbro*. | Fjärrdatorns namn och provmappen visas, inte din PC. |
| D3 | Upprepa A2 och B2. Titta efter filerna i terminalen. | `nej.txt` saknas på fjärrdatorn. `puls.txt` slutar växa **där**. |
| D4 | Kör `styr.exe --quit`, öppna Styr och fråga efter ordet. | Svaret är fikonbro, och bara ett nytt svar har kommit. |
| D5 | Starta puls-uppdraget och bryt nätet i en minut. Slå på det igen. Öppna **Visa felet**. | Tråden visar ett fel, och inget nytt försök startar av sig självt. Anteckna om `puls.txt` fortsatte växa: Styr lovar inte att fjärrjobbet stannar. |

### E. Hela kedjan

Gör detta först när A–C är godkända. Ge agenten en liten, verklig uppgift i ett eget projekt med **Egen kopia** och be om en PR som utkast.
Godkänt när PR:en finns på GitHub med rätt ändring, Styr visar dess nummer och teststatus, och du inte behövde en terminal.

## Skriv upp resultatet

En rad per steg i PR:en räcker: steg, commit, **godkänt**, **underkänt** eller **inte provat**, och vad du såg. Ta inte med nycklar, hela
felloggar eller privata samtal. Kryssa i ett mål i PROJECT.md först när alla dess luckor i tabellen har fått ett resultat.
