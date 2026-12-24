from pathlib import Path
import shutil,sys,re
root=Path(sys.argv[1])
sha=sys.argv[2]
assert re.fullmatch('[a-f0-9]{8}',sha)
for name in ['demo.js','demo.css']:
    shutil.copy(Path(__file__).with_name(name),root/name)
page=root/'index.html'
html=page.read_text(encoding='utf8')
assert '<body>' in html and 'id="demo"' not in html
page.write_text(html.replace('<body>',f'''<body>
<link rel="stylesheet" href="/demo.css">
<aside id="demo"><button id="switch">Trådar</button><span>Exempeldata · {sha}</span><button id="reset">Återställ</button></aside>
<script src="/demo.js"></script>'''),encoding='utf8')
