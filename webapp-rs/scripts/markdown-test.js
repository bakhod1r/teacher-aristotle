#!/usr/bin/env node
// Tests for the chat Markdown renderer in static/app.js. It loads renderMarkdown on its own
// (no browser, no dependencies), checks the supported syntax, and fuzzes it to make sure the
// output only ever contains the tags the renderer itself produces.
//   node scripts/markdown-test.js
const fs = require("fs");
const path = require("path");
const src = fs.readFileSync(path.join(__dirname, "..", "static", "app.js"), "utf8");
const start = src.indexOf("function renderMarkdown(raw)");
const end = src.indexOf("let toastTimer");
if (start < 0 || end < start) throw new Error("renderMarkdown not found in static/app.js");
const escapeHtml = (s) => String(s ?? "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&#39;");
const render = eval("(function(){const applyBionicToHtml=h=>h;" + src.slice(start, end) + "; return renderMarkdown})()");
let fail = 0;

const eq=(name,input,want)=>{const got=render(input); if(got!==want){fail++;console.log('FAIL',name,'\n  got :',got,'\n  want:',want)}};
const has=(name,input,sub)=>{const got=render(input); if(!got.includes(sub)){fail++;console.log('FAIL',name,'\n  got :',got,'\n  need:',sub)}};
const no=(name,input,sub)=>{const got=render(input); if(got.includes(sub)){fail++;console.log('FAIL',name,'\n  got :',got,'\n  must not contain:',sub)}};
// the user's sentences
eq('italic lines',"*Our company don't offer remote work.*\n*What time does the office opens?*",`<p><em>Our company don&#39;t offer remote work.</em><br/><em>What time does the office opens?</em></p>`);
// inline
eq('bold',"**bold**","<p><strong>bold</strong></p>");
eq('bold with star','**a * b**',"<p><strong>a * b</strong></p>");
eq('__bold__','__bold__ text',"<p><strong>bold</strong> text</p>");
eq('snake_case untouched','snake_case_name and my_var_x',"<p>snake_case_name and my_var_x</p>");
eq('arith','2 * 3 * 4 = 24',"<p>2 * 3 * 4 = 24</p>");
eq('strike','~~old~~ new',"<p><del>old</del> new</p>");
eq('code kept','`a*b*c` and `*x*` and `~~y~~`',"<p><code>a*b*c</code> and <code>*x*</code> and <code>~~y~~</code></p>");
eq('bold+code','**with `code` inside**',"<p><strong>with <code>code</code> inside</strong></p>");
// links
has('link','see [docs](https://example.com/a_b_c?x=1&y=2) now','<a href="https://example.com/a_b_c?x=1&amp;y=2" target="_blank" rel="noopener noreferrer">docs</a>');
no('link keeps underscores','[d](https://e.com/_x_/y)','<em>');
no('js link','[x](javascript:alert(1))','<a ');
no('data link','[x](data:text/html,hi)','<a ');
has('bare url','go to https://example.com/path, then','<a href="https://example.com/path" ');
has('bare url trailing comma','go to https://example.com/path, then',', then');
no('quote breakout','[x](https://a.com/"onmouseover="alert(1))','onmouseover="');
no('html injected','<img src=x onerror=alert(1)>','<img');
no('script','<script>alert(1)</script>','<script');
// blocks
has('h4','#### small','<h3>small</h3>');
has('h1','# big','<h2>big</h2>');
eq('hr','a\n\n---\n\nb',"<p>a</p><hr/><p>b</p>");
eq('hr stars','***',"<hr/>");
eq('quote','> one\n> two\n>\n> three',"<blockquote><p>one<br/>two</p><p>three</p></blockquote>");
eq('dot bullets','• one\n• two',"<ul><li>one</li><li>two</li></ul>");
eq('plus bullets','+ one\n+ two',"<ul><li>one</li><li>two</li></ul>");
eq('ol paren','1) one\n2) two',"<ol><li>one</li><li>two</li></ol>");
eq('ol start','3. x\n4. y',`<ol start="3"><li>x</li><li>y</li></ol>`);
eq('nested','- a\n  - b\n  - c\n- d',"<ul><li>a<ul><li>b</li><li>c</li></ul></li><li>d</li></ul>");
eq('nested 4sp + ol','1. a\n    - b\n2. c',`<ol><li>a<ul><li>b</li></ul></li><li>c</li></ol>`);
eq('nested back out 2 levels','- a\n  - b\n    - c\n- d',"<ul><li>a<ul><li>b<ul><li>c</li></ul></li></ul></li><li>d</li></ul>");
has('task done','- [x] done','<li class="task"><span class="task-box" role="img" aria-label="done">☑</span> done</li>');
has('task todo','- [ ] todo','aria-label="not done">☐</span> todo');
eq('list then para','- a\n- b\ntext after',"<ul><li>a</li><li>b</li></ul><p>text after</p>");
eq('wrapped item','- first line\n  continues here\n- second',"<ul><li>first line<br/>continues here</li><li>second</li></ul>");
eq('star item vs italic','* item *x* here',"<ul><li>item <em>x</em> here</li></ul>");
// tables
eq('table','| a | b |\n|---|:-:|\n| 1 | 2 |\n| 3 | 4 |',`<div class="md-table"><table><thead><tr><th>a</th><th style="text-align:center">b</th></tr></thead><tbody><tr><td>1</td><td style="text-align:center">2</td></tr><tr><td>3</td><td style="text-align:center">4</td></tr></tbody></table></div>`);
eq('table no outer pipes','a | b\n--|--\n1 | 2',`<div class="md-table"><table><thead><tr><th>a</th><th>b</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table></div>`);
has('table inline md','| h |\n|---|\n| **x** `c` |','<td><strong>x</strong> <code>c</code></td>');
has('table short row','| a | b |\n|---|---|\n| 1 |','<td>1</td><td></td>');
has('table escaped pipe','| a |\n|---|\n| x \\| y |','<td>x | y</td>');
eq('table header only','| a | b |\n|---|---|',`<div class="md-table"><table><thead><tr><th>a</th><th>b</th></tr></thead></table></div>`);
eq('pipe text not table','a | b and c',"<p>a | b and c</p>");
eq('table then para','| a |\n|---|\n| 1 |\n\nafter',`<div class="md-table"><table><thead><tr><th>a</th></tr></thead><tbody><tr><td>1</td></tr></tbody></table></div><p>after</p>`);
// code
eq('fence','```go\nfmt.Println("x")\n```',`<pre><code>fmt.Println(&quot;x&quot;)\n</code></pre>`);
eq('fence keeps md','```\n*a* | **b** > c\n- d\n```',`<pre><code>*a* | **b** &gt; c\n- d\n</code></pre>`);
has('fence between text','before\n```\ncode\n```\nafter','<p>before</p><pre><code>code\n</code></pre><p>after</p>');
no('placeholder chars in input','999  1 ','');
// the 3 sentences + the tutor layout
has('tutor layout','## Answer\nCorrect.\n\n## Concept\nText\n\n## Question\n1. one\n2. two','<h2>Answer</h2><p>Correct.</p><h2>Concept</h2><p>Text</p><h2>Question</h2><ol><li>one</li><li>two</li></ol>');

const toks=['*','**','_','__','~~','`','```','\n','\n\n','- ','  - ','1. ','2) ','> ','>','|','---','| a | b |','|---|---|','#','## ','[x](https://a.com/b)','[x](javascript:1)','https://e.com/x_y_','<b>','</p>','<script>','"',"'",'&','&amp;','word',' ','\t','• ','[ ] ','[x] ','','','0','5'];
const allowed=new Set(['p','br','strong','em','del','code','pre','a','h2','h3','hr','blockquote','ul','ol','li','span','div','table','thead','tbody','tr','th','td']);
let seed=12345; const rnd=()=>{seed=(seed*1664525+1013904223)>>>0; return seed/4294967296;};
let bad=0, n=40000, t0=Date.now(), slow=0;
for(let k=0;k<n;k++){
  let s=''; const len=1+Math.floor(rnd()*40);
  for(let i=0;i<len;i++) s+=toks[Math.floor(rnd()*toks.length)];
  let h; const a=Date.now();
  try{ h=render(s);}catch(e){bad++; if(bad<4) console.log('THROW',JSON.stringify(s),e.message); continue;}
  if(Date.now()-a>50){slow++; if(slow<3)console.log('SLOW',JSON.stringify(s));}
  for(const m of h.matchAll(/<\/?([a-zA-Z0-9]+)([^>]*)>/g)){
    const tag=m[1].toLowerCase(), attrs=m[2];
    if(!allowed.has(tag)){bad++; if(bad<4)console.log('BAD TAG',JSON.stringify(s),m[0]);}
    if(tag==='a' && m[0][1]!=='/' && !/^ href="https?:\/\/[^"\s<>]*" target="_blank" rel="noopener noreferrer"$/.test(attrs)){bad++; if(bad<4)console.log('BAD A',JSON.stringify(s),m[0]);}
    if(tag!=='a' && /on\w+\s*=|javascript:/i.test(attrs)){bad++; if(bad<4)console.log('BAD ATTR',m[0]);}
  }
  if(/[-]/.test(h)){bad++; if(bad<4)console.log('PLACEHOLDER LEAK',JSON.stringify(s),JSON.stringify(h));}
}

// worst-case lengths
for(const [name,unit] of [['**a ','**a '],['*a ','*a '],['| a ','| a '],['- ','- x\n  '],['[x](','[x]('],['_a ','_a '],['~~a ','~~a '],['https://','https://a.b/']]){
  const s=unit.repeat(5000); const a=Date.now(); render(s); if(Date.now()-a>500){bad++;console.log('SLOW long input',name);}
}

if (bad) fail += bad;
console.log(fail ? fail + " problem(s)" : "markdown renderer: all checks passed");
process.exit(fail ? 1 : 0);
