# Så samordnar vi Styr
<!-- för: Christoffer -->

Du kan följa arbetet från mobilen i en enda Claude Code-chatt. Skriv vad du vill ändra eller svara på en öppen fråga.
Samordnaren väljer nästa uppgift, följer upp den och samlar resultaten här i chatten. Det här beskriver hur vi utvecklar Styr.
Samordningen flyttade dit från Codex den 24 december 2026. Tills vidare görs allt arbete med Claude.

## När jag tittar in

Rapporten börjar med vad du kan prova och vad som behöver ditt beslut. Sedan kommer vad som pågår, vad som är
blockerat och vem som tar nästa steg. Varje beslut får en rekommendation med skäl. Ett uteblivet svar lämnar
beslutet öppet. Under tiden går andra, oberoende uppgifter vidare.

## Så väljer vi arbete

1. Läs senaste beskedet från dig, [projektmålen](PROJECT.md) och de öppna ändringsförslagen. Håll isär gamla Styr och styr-next.
   Homelab och devkit anger hur vi arbetar. De ingår inte i kön med produktändringar.
2. Jämför pågående Claude Code-sessioner lokalt och i molnet, workshop och GitHub. Anteckna uppgift, ansvarig,
   länk, startversion, gren, berörda filer och nästa kontroll i chatten. Skriv okänd när en session inte går att nå.
3. Prioritera förlorat arbete, felaktiga godkännanden, hängningar och hinder för en fungerande Windows-prototyp. Följ sedan
   projektmålen i ordning. Kontrollera att en äldre rapport fortfarande gäller i den senaste samlade versionen.
4. Håll ett meningsfullt Claude Code-uppdrag igång när det finns ledigt arbete. Ge nästa agent en avgränsad uppgift,
   egen arbetskopia och gren, ett förväntat resultat och ett sätt att bevisa det. Sonnet tar tydliga uppgifter,
   Opus tar analys och granskning. En person eller agent ansvarar för att föra ihop ändringar i samma filer.
5. Vid avbrott, kontrollera först om jobbet lever och om något redan har sparats. Skicka aldrig om ett osäkert jobb
   på chans. Välj en annan uppgift om den första väntar. När kön är tom, redovisa det och invänta nya behov.

## Var vi kör

- Windows och den installerade appen provas på PC. Följ [driftreglerna](DRIFT.md).
- Arbete som skickas till tincan går via workshop med en egen appsession över SSH per uppgift.
  Prova först att Claude verkligen startar över vanlig SSH i rätt projekt enligt [startkontrollen](STYR-SSH.md). Använd aldrig en administratörsprofil.
- Claude Code i molnet passar för isolerade uppgifter i styr-next. Spara länken vid start. Läs slutrapporten
  i Claude-appen och jämför med GitHub. En skapad session bevisar bara att uppdraget tagits emot.
- En schemalagd kontroll hör till samordnarens chatt. Utan den kan uppföljningen dröja.

## När något är klart

Följ [projektreglerna](../AGENTS.md) och [testbeskrivningen](ARCHITECTURE.md). Skriv ett prov som visar felet först.
Arbeta i isolerade testmiljöer. Spara fungerande steg på grenen. Kontrollera slutkoder, devkit-regler och dokumentation.
Skilj mellan vad agenten rapporterat, vad som verifierats på samma version och vad som återstår.
En simulering visar bara det som simulerades. Prova användarflödet på riktigt och ange hur du själv kan upprepa det.

En annan agent granskar ändringen. Låt förslaget stå som utkast tills granskning och kontroller är klara.
För styr-next kräver main ditt ja och en annan person eller agent än författaren som slår ihop ändringen.
Håll antalet beroenden så lågt som möjligt. Fråga innan ett nytt paket läggs till.

## Vem fattar beslut när du är borta?

Den som startar en session ansvarar för leveransen, inklusive granskning, rättningar, tester och kontroll av byggpaketet
på rätt version. Samordnaren följer upp alla startade Claude Code-sessioner. När en agent blir klar eller behöver hjälp ska den
meddela samordnaren direkt om verktyget tillåter det. Samordnaren kontrollerar även avslutade och blockerade uppdrag.
En schemalagd kontroll är reservvägen om en signal saknas. Starta nästa relevanta jobb när det föregående är bedömt.

Samordnaren avgör hur vi genomför isolerade tester och återställbara ändringar inne i arbetsmiljön.
Det inkluderar lokala testportar och den godkända förhandsvisningen bakom befintlig inloggning.
Behåll den senast granskade versionen med godkänd pipeline och webbläsarprov. Använd bara exempeldata där.
Flytta aldrig en riktig agentserver eller privata trådar till webbsidan.

Skriv upp frågor för Christoffer i chatten när beslutet gäller själva produkten, en ny kostnad, ett nytt beroende,
inloggning, utökad åtkomst eller ingrepp på värddatorn. Beskriv vad det gäller, vem som påverkas och vad vi rekommenderar.
Övriga uppgifter går vidare. Reglerna för installation och godkännande av ändringar på main gäller fortfarande.
Administratörsjobb går via Countersign och review med separat administratörskonto enligt driftreglerna.
Skriv aldrig ut nycklar eller hela agentloggar.

Skriv **pausa** i samordnarens chatt för att stoppa nya uppdrag och schemat. Pågående jobb lämnas i fred.
Använd befintlig kvot. Starta inte betald extraanvändning. Vid kvotstopp väntar vi på återställning.
Godkänn aldrig automatiskt. Alla jobb inklusive macOS, oberoende granskning och ditt ja ska gälla samma
commit innan den går till main. Om den ändras behövs en ny kontroll och ett nytt ja.

## Om en ny chatt tar över

Bekräfta först att den förra samordnaren och dess schema har stannat. Läs bara tills det är säkert.
Börja med den senaste rapporten i samordnarens chatt och öppna beslut. Om chatten saknas, utgå från projektets
öppna ändringsförslag på GitHub och jämför med agenternas pågående jobb. Varje överlämning ska ange
ansvarig tråd, länk, gren, exakt version, provresultat och nästa steg. Läs om aktuella grenar och sessioner före nästa uppdrag.
En gammal rapport är en ledtråd. Bekräfta dagens läge innan du markerar något klart eller startar om arbete.
