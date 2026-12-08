// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Every example of `basic-describe.md` sections 1 to 9 parses, and formats to text that parses to the
//! same tree.  Tests are named by section.

use basic_syntax::*;

fn ok(src: &str) -> Program {
    let p = parse(src);
    assert!(p.errors.is_empty(), "errors {:?} in:\n{}", p.errors, src);
    let text = format_program(&p.program);
    let q = parse(&text);
    assert!(q.errors.is_empty(), "formatted text has errors {:?}:\n{}\n-- from --\n{}", q.errors, text, src);
    assert_eq!(p.program, q.program, "tree changed by formatting:\n{}\n-- from --\n{}", text, src);
    let again = format_program(&q.program);
    assert_eq!(text, again, "format is not idempotent for:\n{}", src);
    p.program
}

fn codes(src: &str) -> Vec<&'static str> {
    parse(src).errors.iter().map(|e| e.code).collect()
}

#[test]
fn s1_1_comments_and_continuation() {
    ok("* a comment line\n! also a comment line\nx = 1 ; * trailing comment\nrem a remark\n");
    ok("x = rem(a, b)\n");
    assert!(!codes("x = rem (a, b)\n").is_empty());
    ok("crt 'a', 'x',\n'y'\n");
    ok("x = 1 +~\n   2\n");
    ok("crt 'a'\r\ncrt 'b'\r\n");
    ok("x = 1 ! 0\n");
}

#[test]
fn s1_2_tokens() {
    ok("x = 1e3\n");
    ok("x = 0x1F\ny = .5\nz = 3.5\n");
    ok("a = 'it\"s'\nb = \"it's\"\nc = \\say 'both' \"ok\"\\\n");
    ok("TI.PAD = 1\nti.pad = 2\nx__y = 3\n");
    ok("ins (i + 3) * 2 before s<1>\n");
    assert_eq!(codes("crt 'abc\n"), vec!["B0002", ]);
    assert!(codes("crt 12345678901234567890\n").contains(&"B0010"));
}

#[test]
fn s1_3_labels() {
    ok("done:\n   crt 'x'\n10 crt 'x'\n20: crt 'y'\n   goto done\n   goto 10\n");
    ok("start: * a label then a comment\n   crt 1\n");
}

#[test]
fn s1_4_program_kinds() {
    ok("program zz\ncrt 1\nend\n");
    ok("subroutine name(a, b)\nreturn\nend\n");
    ok("subroutine s(a, b = 7, c = 'none') var.args\nreturn\nend\n");
    ok("subroutine s(a, b = -1, c = @true) var.args\nreturn\nend\n");
    ok("subroutine s(mat a)\nreturn\nend\n");
    ok("function twice(n)\nreturn n * 2\nend\n");
    ok("class c inherits base as v max.args 3\n   public x\nend\n");
    ok("crt 1\nend\n");
    assert!(codes("crt 1\nsubroutine s\n").contains(&"B0012"));
    assert!(codes("subroutine s\nsubroutine t\n").contains(&"B0012"));
    assert!(codes("end\ncrt 1\n").contains(&"B0009"));
    ok("end\n* trailing comment is fine\n");
}

#[test]
fn s1_5_directives() {
    ok("$include syscom keys.h\n$include other.h\n");
    ok("$catalog name local\n$catalog\n");
    ok("$define x 1\n$define s 'str'\n$define flag\n");
    ok("$ifdef a and b\n   crt 1\n$else\n   crt 2\n$endif\n");
    ok("$ifndef a\n   crt 1\n$endif\n");
    ok("$mode partial.expressions, trap.unused\n$mode -explicit\n");
    ok("$nocase.strings\n$dict file\n$execute 'cmd'\n$debug\n$list on\n$page\n$no.symbols\n$no.xref\n$sdcall\n$internal\n$flags\n$recursive\n$explist\n");
    ok("equate name to 'v', other to char(10)\nequate cust.name to rec<3>\nequate k to @fm, m to mat1(2, 3)\n");
    ok("file name\n");
    ok("$include syscom keys.h ;* the keys\n");
}

#[test]
fn s1_6_messages_programs_parse() {
    // the compile-output sample's mistakes are reported with lines, not columns hidden
    let p = parse("x = (1\nlabel nolabel\n");
    assert!(p.errors.iter().all(|e| e.span.line >= 1 && e.span.col >= 1));
}

#[test]
fn s2_data_and_variables() {
    ok("x = vartype(y)\nif assigned(x) then crt 1\nif unassigned(x) then crt 2\n");
    ok("dim m(10)\ndim a(3, 4)\ndim v(n), w(n * 2, 5)\n");
    ok("mat m = 0\nmat a = mat b\nif mat a = mat b then crt 1\nmatbuild v from m, 1, 3\nmatbuild v from m\nmatparse m from s, ','\nredim m(5)\n");
    ok("x = m(0)\nm(5) = 3\n");
    ok("common /name/ a, b(5)\ncommon // x\ncommon a, b\n");
    ok("common /acct/ a, b session\ncommon /tmp/ c run\n");
    ok("clearcommon\n");
    ok("x = @fm : @vm : @sm : @tm : @im\ny = @true + @false\nz = @sdsys\ncrt @userno, @day, @month, @year, @year4\n");
    ok("crt @crtwide, @crthigh, @lptrwide, @lptrhigh, @level, @term.type, @line, @build.time\n");
    ok("@id = 'a'\n@record = r\n@ans = 1\n@user0 = 5\n@date = 1\n@time = 2\n@selected = 0\n");
    ok("crt @exception, @exception.data, @exception.origin, @exception.stack\ncrt @(10, 5)\ncrt @(-1)\ncrt @(-9, 3)\n");
}

#[test]
fn s3_1_precedence_tree() {
    use basic_syntax::BinOp::*;
    fn expr_of(src: &str) -> Expr {
        let p = ok(src);
        match &p.body[0].kind {
            StmtKind::Assign { value, .. } => value.clone(),
            other => panic!("not an assignment: {:?}", other),
        }
    }
    // 2**3**2 is (2**3)**2: left to right
    match expr_of("x = 2**3**2\n") {
        Expr::Binary(Pow, l, r, _) => {
            assert!(matches!(*l, Expr::Binary(Pow, ..)));
            assert!(matches!(*r, Expr::Num(..)));
        }
        e => panic!("{:?}", e),
    }
    // -2**2 is (-2)**2: unary binds to the item
    match expr_of("x = -2**2\n") {
        Expr::Binary(Pow, l, _, _) => assert!(matches!(*l, Expr::Unary(UnOp::Neg, ..))),
        e => panic!("{:?}", e),
    }
    // 1 or 0 and 0 is (1 or 0) and 0
    match expr_of("x = 1 or 0 and 0\n") {
        Expr::Binary(And, l, _, _) => assert!(matches!(*l, Expr::Binary(Or, ..))),
        e => panic!("{:?}", e),
    }
    // 1:2+3 is 1:(2+3)
    match expr_of("x = 1:2+3\n") {
        Expr::Binary(Cat, _, r, _) => assert!(matches!(*r, Expr::Binary(Add, ..))),
        e => panic!("{:?}", e),
    }
    // multiplication binds tighter than addition, comparison looser than concatenation
    match expr_of("x = a + b * c = d : e\n") {
        Expr::Binary(Eq, l, r, _) => {
            assert!(matches!(*l, Expr::Binary(Add, ..)));
            assert!(matches!(*r, Expr::Binary(Cat, ..)));
        }
        e => panic!("{:?}", e),
    }
    // format qualifier is looser than +, tighter than :
    match expr_of("x = a + b 'R#5' : c\n") {
        Expr::Binary(Cat, l, _, _) => assert!(matches!(*l, Expr::Format(..))),
        e => panic!("{:?}", e),
    }
    ok("x = 10/4\ny = 7//2\nz = a ^ b\nw = 'ABC' ~= 'abc'\nv = a matches '0N'\nu = a cat b\n");
    ok("x = a eq b\nx = a ne b\nx = a lt b\nx = a gt b\nx = a le b\nx = a ge b\nx = a # b\nx = a <> b\nx = a >< b\nx = a <= b\nx = a =< b\nx = a #> b\nx = a >= b\nx = a => b\nx = a #< b\nx = a = b\nx = a < b\nx = a > b\n");
    ok("x = a & b\ny = a ! b\nz = a and b\nw = a or b\nv = a andalso b orelse c\n");
    ok("x = not(a)\ny = not a\nz = - a\nw = +a\n");
    ok("x = '10' < '9'\ny = '1.0' = '1'\nz = '' = 0\nq = ' 1' = '1'\n");
}

#[test]
fn s3_2_element_and_substring_references() {
    ok("x = rec<3>\ny = rec<3, 2>\nz = rec<3, 2, 1>\nw = rec<-1>\nrec<1, 2> = 5\n");
    ok("x = s[1, 5]\ny = s[3]\nz = s[',', 2, 2]\nw = s[',', 2, *]\ns[1, 2] = 'ab'\n");
    ok("x = c{'name'}\ny = c{'a/b'}\nz = c{'a', 'b'}\nc{'x'} = 1\n");
    ok("x = o->m(1, 2)\ny = o->p\no->p = 3\nz = o->a->b\n");
    ok("x = rec<3>[1, 5]\n");
    ok("x = a<b>\ny = a<b><>c\nz = a<b> = c\nw = a<1>=5\n");
    ok("if a<1> < b then crt 1\nif x < y then crt 2\nif x<y then crt 3\nif x<=y then crt 4\n");
    ok("x = r<f<1>>\ny = r<f(2)>\nz = r<(a < b)>\n");
    assert!(codes("x = a<b and c>d\n").contains(&"B0015"));
}

#[test]
fn s3_3_conditional_expression() {
    ok("v = if cond then a else b\nw = if x > 1 then 'y' else 'n'\n");
    assert!(codes("v = if cond then a\n").contains(&"B0014"));
}

#[test]
fn s3_4_format_qualifier() {
    ok("crt 12 'R#5'\nx = 12 'R#5'\ny = fmt(12, 'R#5')\nz = a (b)\nw = x y\n");
    ok("x = rec<1> 'L#10' : @vm : rec<2> 'R#8'\n");
}

#[test]
fn s3_5_assignment_forms() {
    ok("x = e\nx += e\nx -= e\nx *= e\nx /= e\nx := e\n");
    ok("x<f, v, s> = e\nx[s, l] = e\nc{path} = e\no->prop = e\nmat m = e\n");
    ok("x = 5\nx += 2\nx *= 3\nx -= 1\nx /= 4\nx := 'z'\n");
}

#[test]
fn s3_6_function_calls() {
    ok("x = oconv(y, 'D')\nz = field(s, ',', 2)\nq = len(s) + abs(-3)\nw = deffun_name()\n");
    ok("call s(a, b)\ncall @v(a, b)\ncall s()\ncall s(mat m, x<1>, (y), 'lit')\n");
}

#[test]
fn s4_1_if() {
    ok("if c then crt 1\n");
    ok("if c then x = 1 else x = 2\n");
    ok("if c then crt 1 ; crt 2\n");
    ok("if c then crt 1\nelse crt 2\n");
    ok("if c else crt 2\n");
    ok("if c then\n   crt 1\n   crt 2\nend else\n   crt 3\nend\n");
    ok("if c\nthen crt 1\n");
    ok("if c then\n   if d then crt 1 else crt 2\nend\n");
    ok("if a then\n   crt 1\nend else if b then\n   crt 2\nend else\n   crt 3\nend\n");
    ok("if c then null ;* nothing\n");
    ok("if c then ;* header comment\n   crt 1\nend\n");
}

#[test]
fn s4_2_case() {
    ok("begin case\n   case x = 1\n      crt 'a'\n   case x = 2\n      crt 'b'\n   case 1\n      crt 'c'\nend case\n");
    ok("begin case\n* nothing here\n   case a and b\n      crt 1\nend case\n");
}

#[test]
fn s4_3_loop() {
    ok("loop\n   crt 1\n   while x < 5 do\n   x += 1\nrepeat\n");
    ok("loop\n   readnext id else exit\n   crt id\nrepeat\n");
    ok("loop while readnext id do\n   crt id\nrepeat\n");
    ok("loop\n   until x > 3\n   continue\n   exit\nrepeat\n");
    ok("loop while readseq line from f else null do\n   crt line\nrepeat\n");
}

#[test]
fn s4_4_for() {
    ok("for i = 1 to 10\n   crt i\nnext i\n");
    ok("for i = 1 to 10 step 2\n   crt i\nnext\n");
    ok("for v = 1, 2, 3\n   crt v\nnext v\n");
    ok("for each v in s delimiter ','\n   crt v\nnext v\n");
    ok("for each v in s\n   crt v\nnext v\n");
    ok("for i = 5 to 1 step -1\n   crt i\nnext i\n");
    assert!(codes("for i = 1 to 2\nnext j\n").contains(&"B0008"));
}

#[test]
fn s4_5_jumps() {
    ok("goto done\ngosub sub1\nreturn\nreturn to top\n");
    ok("on e goto l1, l2, l3\non e gosub a, b\n");
    ok("on e goto l1, l2 else crt 'out of range'\n");
    ok("done:\n   stop\n");
}

#[test]
fn s4_6_ending_and_handing_over() {
    ok("stop 'msg'\nstop\nabort 'bad'\nabort\nchain 'command'\n");
    ok("execute 'cmd' capturing v\nexecute 'cmd' silent\nexecute 'cmd' returning r passlist l rtnlist m stacklist trapping aborts\n");
    ok("phantom 'x'\nset.exit.status 2\nquit\nnull\n");
    // (DF-32: these two parse - the checker refuses them as removed forms, B0159 / B0160 - with the word as the FIRST item)
    ok("execute query \"list orders with total > :t\" using t capturing out\nexecute command run.report with a, b\n");
}

fn first_item_is_word(src: &str, word: &str) -> bool {
    let p = ok(src);
    matches!(&p.body[0].kind, StmtKind::Generic { items, .. } if matches!(items.first(), Some(Item::Kw(k)) if k == word))
}

#[test]
fn df32_e1_query_and_command_are_the_removed_word_only_first_and_before_a_value() {
    for src in ["execute query 'x'\n", "execute QUERY $'list {f}'\n", "execute query 5\n", "execute query s\n", "execute query(x)\n", "execute query query\n"] {
        assert!(first_item_is_word(src, "query"), "{}", src);
    }
    assert!(first_item_is_word("execute command run_report with a, b\n", "command"));
    // not a value start: an ordinary name
    for src in [
        "execute query\n",
        "execute command capturing out\n",
        "execute command with a\n",
        "execute query using a\n",
        "execute query returning r\n",
        "execute query silent\n",
        "execute query ; print 1\n",
        "execute query // a comment\n",
        "execute s capturing query\n",
        "execute 'x' using a returning command\n",
    ] {
        let p = ok(src);
        let StmtKind::Generic { items, .. } = &p.body[0].kind else { panic!("{}", src) };
        assert!(!items.iter().any(|i| matches!(i, Item::Kw(k) if k == "query" || k == "command")), "{}: {:?}", src, items);
    }
}

#[test]
fn s4_9_local_routines() {
    ok("deffun twice(n) local\ndeffun ext(a, b) calling \"!catname\"\ngosub tally(3, 4, ans)\ncrt twice(5)\nstop\nlocal subroutine tally(a, b, c)\n   private w\n   w = a + b ; c = w\n   return\nend\nlocal function twice(n)\n   return n * 2\nend\n");
    ok("deffun f(a) key \"F5\"\ndeffun g(a) var.args\n");
}

#[test]
fn s5_files() {
    ok("open 'orders' to f then null else stop\nopen 'dict', 'orders' to d else stop\nopen 'x' readonly non.transactional sync to f else stop\n");
    ok("openpath '/tmp/x' to f else crt 'no'\nopentemp to t then null else null\nclose f\n");
    ok("read v from f, id then crt 'yes' else crt 'no'\nreadl v from f, id locked crt 'busy' then null else null\nreadu v from f, id locked stop on error stop then null else null\n");
    ok("readv x from f, id, 3 else null\nreadvu x from f, id, 0 locked null else null\nmatread m from f, id else null\nmatreadu m from f, id on error null else null\n");
    ok("recordlockl f, id locked null\nrecordlocku f, id on error null\nfilelock f locked null\nfileunlock f\nrelease\nrelease f\nrelease f, id\n");
    ok("lock 5 then null else null\nunlock 5\nunlock\nx = recordlocked(f, id)\n");
    ok("readu v from f, id then\n   crt 1\nend else\n   crt 2\nend\n");
    ok("readu v from f, id locked\n   crt 'busy'\nend then\n   crt 1\nend else\n   crt 2\nend\n");
}

#[test]
fn s5_writing() {
    ok("write v to f, id\nwrite v to f, id on error stop\nwrite v on f, id\nwriteu v to f, id\nwritev v to f, id, 3\nwritevu v to f, id, 3\nmatwrite m to f, id\nmatwriteu m to f, id\n");
    ok("write v to f creating.seqkey idvar\ndelete f, id\ndeleteu f, id on error null\nclearfile f\n");
}

#[test]
fn s5_select_lists() {
    ok("select f\nselect f to 1\nsselect f to 2 right.aligned descending\nselectv f to v\nreadnext id then null else null\nreadnext id, vpos, spos from 1 else null\nreadnext id from v else null\n");
    ok("readlist v from 1 then null else null\nformlist arr to 1\nclearselect\nclearselect 1\nclearselect all\n");
    ok("savelist 'n' then null else null\ngetlist 'n' to 1 else null\ngetlistv 'n' to v else null\ndeletelist 'n'\nwritelist v on 'n'\nmovelist 1 to 2\nmovelist 1 to 2 keep\nx = selectinfo(1, 1)\n");
}

#[test]
fn s5_transactions() {
    ok("begin transaction\n   commit\n   rollback\nend transaction\n");
    ok("transaction start\ntransaction commit\ntransaction abort\n");
    ok("begin transaction\n   if x then commit else rollback\nend transaction\n");
}

#[test]
fn s5_triggers_and_execute() {
    ok("subroutine trig(mode, id, data, on.error)\n   @trigger.return.code = 1\n   return\nend\n");
    ok("execute 'WHO' capturing cap\nexecute 'x' silent returning r\n");
}

#[test]
fn s5_sequential_and_os() {
    ok("openseq path append to f then null else null\nopenseq path overwrite to f else null\nopenseq path readonly to f else null\nopenseq path creating to f else null\nopenseq path shared to f else null\nopenseq file, record to f else null\n");
    ok("readseq line from f then null else null\nreadblk v from f, 10 then null else null\nget v, 1 setting c from f until t returning r waiting 5 then null else null\n");
    ok("writeseq v to f then null else null\nwriteseqf v to f else null\nwriteblk v to f else null\nsend v : to f else null\nweofseq f\nseek f, 0, 0 else null\nnobuf f\nflush f else null\ntimeout f, 5\nstatus v from f\n");
    ok("deleteseq path then null else null\nosread v from path then null else null\noswrite v to path\nosdelete path\nreadcsv v from f else null\nwritecsv v on f else null\nreadjson v from f else null\nwritejson v on f else null\n");
    ok("os.execute cmd capturing v\nos.execute cmd silent\nopen.socket 'host', 80 to s else null\nsendmail m\n");
}

#[test]
fn s6_output() {
    ok("print 'a', 'b' : 'c'\nprint 'x' :\ncrt\ncrt 'y'\ndisplay 'z'\nprint on 1 'x'\nprint on 1 a, b\n");
    ok("heading 'P'\nheading no.eject on 1 'x'\nfooting 'x'\npage\npage on 1\npage on 1 2\nprinter on\nprinter off\nprinter close\nprinter close on 1\nprinter reset\nprinter file on 1 f, rec\nprinter name p\nprinter display\n");
    ok("hush on\nhush off\nhush x\ncomo on name\n");
    ok("crt @(0, 0) : 'x'\ncrt @(10) : 'y'\ncrt @(-13) : 'rev' : @(-14)\n");
    ok("input v\ninput v, 5\ninput v, 5, '.'\ninput v, 5 :\ninput v hidden\ninput v no.echo raw overlay upcase waiting 5 then null else null\n");
    ok("input @(10, 5), 20 : v\ninput @(10, 5), 20, '_' : v format\ninputif v then null else null\ninputfield v, 10\ninputfield v, 10, 'X'\n");
    ok("inputnull c\ninputtrap chars goto l1, l2\ninputerr msg\nclearinput\ndata 'a', 'b'\ncleardata\nprompt ''\n");
    ok("x = keyin()\ny = keyin(5)\nkeyedit 1, 2\nkeyexit 1\nkeytrap 1, 2\nz = bindkey(1, 2)\necho on\necho off\nbreak off\nbreak on\nbreak clear\nset.break.handler h\nremove.break.handler\n");
    ok("screen msgbox 'text' returning r then null else null\n");
}

#[test]
fn s7_errors() {
    ok("try\n   call process.account(id)\ncatch account.invalid\n   crt 'not valid: ' : @exception.data\ncatch sys.program.div_zero\n   null\nend\nthrow 'account.invalid.closed', id\n");
    ok("try\n   x = 1\ncatch sys$any dumping\n   null\ncatch sys$unhandled\n   null\nend\n");
    ok("x = caught('a', 1)\nthrow my.err\n");
    ok("debug\npdump\n");
}

#[test]
fn s8_dates() {
    ok("x = oconv(0, 'D')\ny = date()\nz = oconv(12345, 'MD2')\nw = iconv('123.45', 'MD2')\nq = oconv(1234567, 'MD2,$')\n");
    ok("t = timedate()\ne = epoch()\nd = mvdate(e)\n");
}

#[test]
fn s9_objects_collections_python() {
    ok("class counter inherits base(1) as b, other\n   private total = 0\n   public readonly name = 'x'\n   restricted r\n   public subroutine add(n)\n      total += n\n   end\n   public function value()\n      return total\n   end\n   get size\n      return total\n   end\n   set size(v)\n      total = v\n   end\n   create.object\n      total = 0\n   end\n   destroy.object\n      null\n   end\nend\n");
    ok("o = object('name', 1, 2)\no->add(1)\nx = o->value()\no->p = 3\ncrt objinfo(o, 0), objinfo(o, 1)\no = ''\ninherit obj\ndisinherit obj\n");
    ok("c = collection()\nc{'a'} = 1\nc{'a/b'} = 2\nx = c{'a'}\ndel c{'a'}\nif element.exists(c{'x'}) then null\nc2 = collection(c)\n");
    ok("x = jparse(s)\ny = jbuild(c)\nz = jpath(c, 'a')\n");
    ok("os.execute 'ls' capturing out\nx = env('HOME')\n");
}

#[test]
fn webmv_additions() {
    ok("x = rec<orders::order.date>\ny = @record<customers::name>\n");
    ok("x = a andalso b\ny = a orelse b andalso c\n");
    ok("on n goto a, b else crt 'none'\n");
    ok("common /s/ a, b session\ncommon /r/ c run\n");
    ok("subroutine price.order(order.id as text, total as number out) api\nreturn\nend\n");
    ok("subroutine p(a as text in, b as number inout, c as boolean = @true) api\nreturn\nend\n");
    ok("execute query 'list orders' using a, b\n");
    ok("test 'prices round'\nassert x = 1\nassert x = 1, 'x is one'\nend\n");
    ok("test pricing\nassert a < b\n");
    ok("$dict orders\nx = {order.date}\ny = {total} * 2 : 'x'\n");
}

#[test]
fn recovery_does_not_cascade() {
    // one bad expression, the block structure around it survives
    let src = "if x = then\n   crt 1\nend else\n   crt 2\nend\ncrt 3\n";
    let p = parse(src);
    assert_eq!(p.errors.len(), 1, "{:?}", p.errors);
    // a bad statement in a loop: one error, the loop still closes
    let src = "loop\n   foo bar\n   crt 1\nrepeat\ncrt 2\n";
    let p = parse(src);
    assert_eq!(p.errors.len(), 1, "{:?}", p.errors);
    // an error in a FOR header keeps the NEXT matched
    let src = "for i = to 3\n   crt i\nnext i\ncrt 9\n";
    let p = parse(src);
    assert_eq!(p.errors.len(), 1, "{:?}", p.errors);
    // two separate mistakes are two errors
    let src = "x = (1\ny = (2\n";
    let p = parse(src);
    assert_eq!(p.errors.len(), 2, "{:?}", p.errors);
    // a missing END is reported once, at the opener
    let src = "if a then\n   if b then\n      crt 1\n   end\ncrt 2\n";
    let p = parse(src);
    assert_eq!(p.errors.len(), 1, "{:?}", p.errors);
}

#[test]
fn comments_survive() {
    let src = "* header\nx = 1 ;* why\n\n\n* about y\ny = 2\n";
    let p = ok(src);
    let text = format_program(&p);
    // (a `*` comment is written `//`, the current form: names row 239)
    assert!(text.contains("// header"));
    assert!(text.contains("x = 1 // why"), "the one trailing comment form is //");
    assert!(text.contains("// about y"));
    // one blank line is kept, two collapse
    assert!(text.contains("\n\n// about y"));
    // a `//` comment stays, a `!` comment is written `//`, and the formatter's output is its own fixed point
    let again = format_program(&ok(&text));
    assert_eq!(again, text);
    assert!(format_program(&ok("! bang\n// slashes\nx = 1\n")).starts_with("// bang\n// slashes\n"));
    assert!(!text.contains("\n\n\n"));
}

#[test]
fn canonical_layout() {
    let p = parse("IF X=1 THEN CRT 'A' ELSE CRT 'B'\nFOR I=1 TO 3\nCRT I\nNEXT I\nx=a<>b\n");
    let text = format_program(&p.program);
    assert_eq!(text, "if x = 1 then crt 'A' else crt 'B'\nfor i = 1 to 3\n   crt i\nnext i\nx = a <> b\n");
}
