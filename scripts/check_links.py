import pathlib, re, sys
broken=[]; total=0
for f in pathlib.Path('.').rglob('*.md'):
    if any(part in {'.git', 'node_modules', '.nuxt', '.output', 'target'} for part in f.parts): continue
    for m in re.finditer(r'\]\(([^)]+)\)', f.read_text(errors='ignore')):
        link=m.group(1).split('#')[0].strip()
        if not link or link.startswith(('http','mailto:')): continue
        total+=1
        if not (f.parent/link).resolve().exists(): broken.append(f'{f}: {link}')
print(f'{total} internal links, {len(broken)} broken')
print('\n'.join(broken))
sys.exit(1 if broken else 0)
