#!/usr/bin/env python3
"""Checks available even in a sandbox with no Rust toolchain.

This is explicitly *not* a substitute for `cargo check`; AGENT_TESTING.md requires
real compilation. It catches truncated/generated source, malformed TOML, missing
workspace paths, conflict markers, and unbalanced Rust delimiters.
"""
from __future__ import annotations
from pathlib import Path
import re
import tomllib

ROOT=Path(__file__).resolve().parents[1]

def rust_balance(path:Path):
    s=path.read_text()
    stack=[]; i=0; line=1; block=0
    pairs={')':'(',']':'[','}':'{'}
    while i<len(s):
        c=s[i]; n=s[i+1] if i+1<len(s) else ''
        if c=='\n': line+=1; i+=1; continue
        if block:
            if c=='/' and n=='*': block+=1; i+=2; continue
            if c=='*' and n=='/': block-=1; i+=2; continue
            i+=1; continue
        if c=='/' and n=='/':
            j=s.find('\n',i); i=len(s) if j<0 else j; continue
        if c=='/' and n=='*': block=1; i+=2; continue
        # raw strings r###"..."### / br###"..."###
        m=re.match(r'(?:b)?r(#{0,16})"',s[i:])
        if m:
            hashes=m.group(1); end='"'+hashes; j=s.find(end,i+m.end())
            if j<0: raise AssertionError(f'{path}:{line}: unterminated raw string')
            line+=s.count('\n',i,j+len(end)); i=j+len(end); continue
        if c=='"':
            j=i+1; esc=False
            while j<len(s):
                if s[j]=='\n': line+=1
                if esc: esc=False
                elif s[j]=='\\': esc=True
                elif s[j]=='"': break
                j+=1
            if j>=len(s): raise AssertionError(f'{path}:{line}: unterminated string')
            i=j+1; continue
        if c=="'":
            mchar=re.match(r"'(?:\\.|[^\\'])'",s[i:])
            if mchar:
                i+=mchar.end(); continue
        if c in '([{': stack.append((c,line))
        elif c in ')]}':
            if not stack or stack[-1][0]!=pairs[c]:
                raise AssertionError(f'{path}:{line}: unmatched {c}; stack={stack[-3:]}')
            stack.pop()
        i+=1
    if block: raise AssertionError(f'{path}: unterminated block comment')
    if stack: raise AssertionError(f'{path}: unclosed delimiters {stack[-5:]}')

for cargo in sorted(ROOT.rglob('Cargo.toml')):
    data=tomllib.loads(cargo.read_text())
    for section in ('dependencies','dev-dependencies','build-dependencies'):
        for name,spec in data.get(section,{}).items():
            if isinstance(spec,dict) and 'path' in spec:
                dep=(cargo.parent/spec['path']).resolve()
                # The Parasolid vendor link is intentionally configured later.
                if 'integrations/parasolid-runner/vendor/parasolid-rs' in str(dep):
                    continue
                if not dep.exists(): raise AssertionError(f'{cargo}: missing path dependency {name}: {dep}')

for rs in sorted(ROOT.rglob('*.rs')):
    text=rs.read_text()
    if any(x in text for x in ('<<<<<<<','=======\n>>>>>>>','>>>>>>>')):
        raise AssertionError(f'{rs}: merge conflict marker')
    rust_balance(rs)

print('static sanity: TOML/path checks and Rust delimiter scan passed')
