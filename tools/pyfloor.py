#!/usr/bin/env python3
"""pyfloor.py —— Python 地板自证：仓里的 Python 在 floor-check 声明的地板上真的能跑。

    python3 tools/pyfloor.py             # 执法：对活树过一遍，不过即红
    python3 tools/pyfloor.py --json      # 同一份判决的 JSON 形（给别的件读）
    python3 tools/pyfloor.py --selftest  # 自检：合成夹具逐层必红 + 执法口的退出码 + 活树一遍
    退出码：0 过；1 有红；2 判不出（用法错、地板读不出、git 不可用、当前解释器低于地板、
            指定的地板解释器不是地板那个版本）。

为什么有它（2026-11-30）：tools/floor-check.sh 只比解释器的版本串。它写着 python3 >= 3.9，
而工具链的 tomllib 面早把实际下限推到 3.11，另有一处 f-string 写法要 3.12——拿系统自带的
3.9.6 把 tools/ 逐件导入，98 个脚本 16 个进不去，地板声明对此一无所知。只声明、不验证的
地板就会这样烂掉。本件补验证那一半。

地板单源：tools/floor-check.sh 的 FLOOR_PY。本件读它，不自持第二份；读不出即退 2。
本件自己必须跑在地板上：当前解释器低于地板即退 2（2026-12-01 攻击评审：在 3.9 上跑，本件的
标准库名单、4300 位整数字面量的限制都跟着旧，判决的方向也跟着错——那种环境里量出来的不算数）。
被检面：git 跟踪的全部 *.py 过静态面；其中 tools/ 顶层的 *.py 另过运行面。

静态面——「这些源码在地板上编译得过」：
  地板解释器在席（PATH 上有 python3.<地板小版本>，或 PYFLOOR_FLOOR_PYTHON 指定）时，用真解释器
  逐件 compile——这就是地板本身，没有近似。指定的那个必须真是地板那个版本：版本对不上即退 2，
  不拿别的版本冒充全验（攻击评审：PYFLOOR_FLOOR_PYTHON 指向 3.14 时它自称全验）；指了个不在的
  文件同样退 2，不悄悄退成近似。
  不在席时三层近似（拦什么、不拦什么，都是拿 3.9 / 3.10 / 3.11 / 3.12 / 3.14 五个真解释器
  量出来的，见 --selftest 的 S2、S3）：
    语法层   ast.parse(…, feature_version=(3, 地板小版本))：拦得住比地板新的文法——match（3.10）、
             except*（3.11）、type 语句与泛型参数（3.12）。
    f-string 层  上一层的开关不管 f-string。3.12 起放开的写法在更早的解释器上都是语法错，这里按记号流
             认出来——替换域 {…} 里有反斜杠、替换域里出现了与外层同一种引号（三引号的要连着三个才算）、
             单引号 f-string 的替换域跨行、替换域里有注释、格式说明里的替换域嵌套两层。字面部分的反斜杠、
             换一种引号的嵌套、三引号 f-string 的替换域跨行，一直合法，不报。
             只在当前解释器 >= 3.12 且地板 < 3.12 时才查：当前解释器更旧时这些写法在语法层就炸。
    编译层   按当前解释器（不低于地板）逐件 compile。文法之外还有符号表阶段的错——模块级的 nonlocal、
             参数重名、return 在函数外、数字字面量超过 4300 位——只有 compile 报，ast.parse 不报
             （攻击评审：这一层的 12 种错此前全放过）。当前解释器比地板新，它比地板多认的文法由语法层拦着。
运行面——「tools/ 逐件导得入」：把每个脚本按「当脚本跑」的同一读法导入（子进程、仓根为工作目录、
  模块搜索路径首位是脚本所在目录、run_name 不是 __main__）。三种判决：
    过      导入即完（模块顶层带 if __name__ == "__main__" 的，不进 main）；
    红      导入时抛异常、低于地板的工具自己报版本不够退出、缺的是标准库里地板上就该有的东西或本仓模块；
    未验    缺的是第三方包——那是环境里装没装，不是地板相容性；本件判不了，就明说判不了（不算过）。
  用的解释器是当前这个；地板解释器在席时再用它跑一遍，那时以它为准（它就是地板）：当前解释器上
  跑不了、地板上跑得了的（新解释器删了旧接口一类）只进注，不算红。
判决的方向（2026-12-01）：当前解释器比地板新时，它没有的名字多半地板上也没有（拼错、记错）——红。
  有一类相反：地板之后才删的旧接口（3.12 删了 unittest.assertEquals 一批别名与 distutils，3.13 删了
  typing.io 与一批过时的模块）。那类按已删名单（REMOVED_*）判「未验」并说明方向：地板上应当有，
  本机验不了。名单按删除它的版本登记、不是全集——名单外的地板后删除会被报红，红的话里写明了这一层
  不确定。地板抬上去之后名单要跟着剪（S4 有一腿钉这件事）。
近似验量不出的两样（地板解释器不在席时）：① 地板之后才进标准库的模块、才加的接口——当前解释器里
  导得进，静态面认不出（typing.override、itertools.batched 一类）；② 当前解释器 >= 3.14 时注解是
  惰性求值的——3.11 上导入即炸的未定义注解名，这里看得见它导得进。装上 python3.<地板小版本>
  本件就自动全验，不用改任何东西。输出里明写这一趟是「全验」还是「近似验」。

牙口由外面问（tools/mutbench.py）：本件的自检住在自己文件里，是自指的——外部突变台拿
tools/mutbench/pyfloor.json 逐处改本件的副本、跑副本的自检，必须红；本件不动、往树里放一个越界的
.py，自检也必须红。在那个台子的子进程里（环境变量 MUTBENCH_CHILD=1）自检跳过 S8（活树那一腿要把
tools/ 逐件导入一遍）。

只读：不写仓内任何文件。导入 tools/*.py 走子进程，一件一进程，炸了或不退出都不连坐。
"""
from __future__ import annotations

import ast
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tokenize
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FLOOR_FILE = "tools/floor-check.sh"
FLOOR_RE = re.compile(r'^FLOOR_PY="(\d+)\.(\d+)"$', re.M)
# 外部突变台（tools/mutbench.py）起的子进程：自检跳过要把 tools/ 逐件导入一遍的那一腿（S8）
CHILD = os.environ.get("MUTBENCH_CHILD") == "1"
# 自检的 S9 起子进程跑缩小树里那份副本的自检——副本的自检里又有 S9。这个变量告诉副本「你就是被 S9 起的」。
ENTRY_CHILD = "PYFLOOR_ENTRY_CHILD"
USAGE = (
    "用法：python3 tools/pyfloor.py            执法（活树）\n"
    "      python3 tools/pyfloor.py --json     同一份判决的 JSON 形\n"
    "      python3 tools/pyfloor.py --selftest 自检（合成夹具 + 执法口 + 活树一遍）"
)
IMPORT_FROM_RE = re.compile(r"cannot import name '([^']+)' from '([^']+)'")
ATTR_RE = re.compile(r"has no attribute '([^']+)'")
# 地板之后被删的标准库模块与接口，按删除它的那个小版本号登记（地板 3.11 之后的全部）。
# 3.12：PEP 594 先行的四个、PEP 632 的 distutils、unittest 一批弃用别名；3.13：PEP 594 其余、lib2to3、
# typing.io 与 typing.re 两个命名空间。3.14 起删的接口本件没登记全——名单外的会报红，红的话里写明了不确定。
REMOVED_MODULES = {
    12: ("asynchat", "asyncore", "distutils", "imp", "smtpd"),
    13: ("aifc", "audioop", "cgi", "cgitb", "chunk", "crypt", "imghdr", "lib2to3", "mailcap", "msilib", "nis",
         "nntplib", "ossaudiodev", "pipes", "sndhdr", "spwd", "sunau", "telnetlib", "uu", "xdrlib"),
}
REMOVED_NAMES = {
    12: ("assertEquals", "assertNotEquals", "assert_", "failUnlessEqual", "failIfEqual", "failUnlessRaises",
         "failUnless", "failIf", "failUnlessAlmostEqual", "failIfAlmostEqual", "makeSuite", "findTestCases"),
}
REMOVED_SUBMODULES = {13: (("typing", "io"), ("typing", "re"))}

# 运行面的导入靴：argv 面与「python3 tools/x.py」一致（argv[0] 是脚本路径），搜索路径首位是脚本目录。
# 不进 main（run_name 不是 __main__）。判决走 stdout 的最后一行 JSON——被导入的脚本自己的 stdout
# 拨到 stderr 去，免得混进判决里。
BOOT = r'''
import json, runpy, sys
p = sys.argv[1]
d = p.rsplit("/", 1)[0] if "/" in p else "."
# 「python3 tools/x.py」的 sys.path 首位是脚本目录、没有别的；-c 起的子进程首位是当前目录（仓根）——去掉它，
# 否则经「import tools.某件」走的包路径在这里找得到、当脚本跑时找不到（独立评审抓出）。
sys.path[:] = [q for q in sys.path if q not in ("", ".", d)]
sys.path.insert(0, d)
sys.argv = [p]
real = sys.stdout
sys.stdout = sys.stderr
try:
    runpy.run_path(p, run_name="__not_main__")
    verdict = {"rc": 0}
except SystemExit as e:
    code = e.code
    verdict = {"rc": code if isinstance(code, int) else (0 if code is None else 1), "type": "SystemExit",
               "msg": str(code)[:200], "module": None}
except BaseException as e:
    verdict = {"rc": 1, "type": type(e).__name__, "msg": str(e)[:200], "module": getattr(e, "name", None)}
sys.stdout = real
print(json.dumps(verdict))
'''
IMPORT_TIMEOUT = 60


class FloorError(Exception):
    """判不出：地板读不出、git 不可用、解释器对不上。证不出的地板即失败——退 2，不当成空集放行。"""


# ---------------------------------------------------------------- 地板单源
def parse_floor(text: str) -> tuple[int, int]:
    """从 floor-check.sh 的文本里读 FLOOR_PY。读不出即 FloorError。"""
    hits = FLOOR_RE.findall(text)
    if len(hits) != 1:
        raise FloorError(f'{FLOOR_FILE} 里 FLOOR_PY="<主>.<次>" 的赋值出现 {len(hits)} 处（应恰 1）——地板单源读不出')
    major, minor = int(hits[0][0]), int(hits[0][1])
    if major != 3:
        raise FloorError(f"地板的主版本是 {major}（本件只认 Python 3）")
    return major, minor


def read_floor(root: Path) -> tuple[int, int]:
    try:
        return parse_floor((root / FLOOR_FILE).read_text(encoding="utf-8"))
    except OSError as e:
        raise FloorError(f"读不了 {FLOOR_FILE}：{e}") from e


def ensure_host_at_floor(version, floor) -> None:
    """本件自己必须跑在地板上：当前解释器低于地板即判不出（那种环境里标准库名单、文法限制都跟着旧）。"""
    if tuple(version[:2]) < tuple(floor):
        raise FloorError(f"当前解释器 {'.'.join(str(x) for x in version[:3])} 低于地板 python3 >= {floor[0]}.{floor[1]}"
                         "——自证件自己就跑不到地板上，判不出；换一个不低于地板的解释器")


def ensure_floor_version(version, floor, interpreter) -> None:
    """自称地板解释器的那个必须真是地板那个版本——不拿别的版本冒充全验。"""
    got = ".".join(str(x) for x in version[:3]) if isinstance(version, (list, tuple)) and version else "？"
    if not isinstance(version, (list, tuple)) or len(version) < 2 or tuple(version[:2]) != tuple(floor):
        raise FloorError(f"地板解释器 {interpreter} 报的版本是 {got}，不是地板 {floor[0]}.{floor[1]}"
                         "——不拿别的版本冒充全验；PYFLOOR_FLOOR_PYTHON 指对了再来（不设它则按 PATH 上的 python3.<地板小版本> 找）")


def tracked_python(root: Path, env: dict | None = None) -> list[str]:
    """git 跟踪的全部 *.py（仓根相对、正斜杠）。git 不可用即 FloorError。

    git 自下而上找仓库：root 自己不是仓库时会找到外面某一层。所以先问 root 是不是仓库的顶层（toplevel
    必须就是 root）——不是就按「不在 git 仓里」判不出，不拿外面那一层的清单当它的。
    """
    try:
        top = subprocess.run(["git", "-C", str(root), "rev-parse", "--show-toplevel"], capture_output=True, env=env)
        r = subprocess.run(["git", "-C", str(root), "ls-files", "-z", "--", "*.py"], capture_output=True, env=env)
    except FileNotFoundError as e:
        raise FloorError("找不到 git——本件靠 git ls-files 取被检面（证不出的地板即失败）") from e
    if r.returncode != 0:
        raise FloorError(f"git ls-files 不可用（退出码 {r.returncode}）：{(r.stderr or b'').decode('utf-8', 'replace').strip()[:160]}")
    got_top = os.path.realpath(top.stdout.decode("utf-8", "surrogateescape").strip() or "/")
    if top.returncode != 0 or got_top != os.path.realpath(str(root)):
        raise FloorError(f"{root} 不是 git 仓的顶层（git 找到的顶层是 {got_top}）——被检面无从取，判不出")
    return sorted(p.decode("utf-8", "surrogateescape") for p in r.stdout.split(b"\0") if p)


# ---------------------------------------------------------------- 静态面
def _syntax_layer(src: str, floor_minor: int) -> str | None:
    """语法层：按地板的文法解析（当前解释器不低于地板，它认得这个开关）。"""
    try:
        ast.parse(src, feature_version=(3, floor_minor))
    except SyntaxError as e:
        return f"语法层：地板 3.{floor_minor} 的文法解析不过——{e.msg}（第 {e.lineno} 行）"
    except ValueError as e:
        # ast.parse 的 ValueError 也都是「这段源码在地板上过不了」：3.11 上超过 4300 位的整数字面量抛的是 ValueError
        # （compile 抛的才是 SyntaxError），更早的版本上源码串里的 NUL 也是。按红报。（Linux Debian 12 的真 3.11 抓出：
        # 这里原先当成「解释器不认 feature_version」判成判不出，整份自检在 3.11 上从 S3 就中止。）
        return f"语法层：地板 3.{floor_minor} 解析不了——{e}"
    except Exception as e:  # noqa: BLE001 —— 解释器自己抛的（畸形 f-string 会让 3.11 的解析器抛 SystemError）：跑不了就是红
        return f"语法层：解析时解释器自己抛了 {type(e).__name__}——这段源码在地板上跑不了"
    return None


def _compile_layer(src: str) -> str | None:
    """编译层：按当前解释器逐件 compile。符号表阶段的错只有它报。"""
    try:
        compile(src, "<pyfloor>", "exec")
    except SyntaxError as e:
        return f"编译层：{e.msg}（第 {e.lineno} 行）——语法层管文法，这一层管符号表阶段的错（nonlocal 没有可绑的名字、参数重名、return 在函数外……）"
    except Exception as e:  # noqa: BLE001 —— SyntaxError 之外，畸形 f-string 还会让 3.11 的编译器抛 SystemError：都算编译不过
        return f"编译层：编译时解释器自己抛了 {type(e).__name__}——{e}"
    return None


_FSTRING_START = getattr(tokenize, "FSTRING_START", None)


def _cross_line(tok) -> str:
    return (f"f-string 层：第 {tok.start[0]} 行——单引号 f-string 的替换域跨了行"
            "（3.12 起才放开；改用三引号或先算好）")


def _fstring_layer(src: str, floor_minor: int) -> str | None:
    """f-string 层：3.12 才放开的写法。只在当前解释器认得 FSTRING_* 记号（3.12 起）时可用。"""
    if _FSTRING_START is None:
        return None
    try:
        toks = list(tokenize.generate_tokens(io.StringIO(src).readline))
    except (tokenize.TokenError, IndentationError, SyntaxError, ValueError):
        return None  # 记号流都切不出来：语法层已经红，这里不重复报
    end_t = tokenize.FSTRING_END
    # 栈里每层是一个 f-string：引号、是否三引号、起始行、此刻是否在它自己的替换域里（深度）、
    # 替换域里的圆括号方括号层数、是否已进到格式说明里、是否已进到格式说明里那个嵌套替换域自己的格式说明。
    def violation(frames: list[dict]) -> str | None:
        """这个记号落在给定各层的替换域里时，有没有 3.12 才放开的写法。

        各层若是嵌套的 f-string，里层整个都算在外层的替换域里，所以对每一层各判一次。
        外层引号出现在替换域里的任何地方（哪怕是里层 f-string 的字面部分或它的起止记号）都不行——
        旧解释器在那里就把外层字符串截断了。
        """
        t, s = tok.type, tok.string
        for fr in frames:
            if fr["depth"] == 0:
                continue
            where = f"第 {tok.start[0]} 行"
            if fr["spec"] and fr["depth"] == 1:
                # 格式说明是字面文本：反斜杠与引号在那里一直合法（f"{x:\\n}"、转义过的引号）；其中的 # 也是文本，
                # 记号流里从来不是注释（量过 3.14 的记号流——原先这里还有一条「格式说明里有注释」，到不了，删了）
                continue
            if "\\" in s:
                return f"f-string 层：{where}——f-string 的替换域里有反斜杠（3.12 起才放开；挪到替换域外面先算好）"
            needle = fr["q"] * 3 if fr["triple"] else fr["q"]
            if needle in s:
                return f"f-string 层：{where}——f-string 的替换域里出现了与外层同一种引号（3.12 起才放开；里层换一种引号）"
            if not fr["triple"] and tok.start[0] != fr["line"]:
                return _cross_line(tok)
            if t == tokenize.COMMENT:
                return f"f-string 层：{where}——f-string 的替换域里有注释（3.12 起才放开）"
        return None

    stack: list[dict] = []
    for tok in toks:
        t, s = tok.type, tok.string
        if t == _FSTRING_START:
            v = violation(stack)  # 里层的起始记号本身就在外层的替换域里
            if v:
                return v
            q = s[-1]
            stack.append({"q": q, "triple": s.endswith(q * 3), "line": tok.start[0], "depth": 0, "bracket": 0, "spec": False, "spec2": False})
            continue
        if t == end_t:
            v = violation(stack[:-1])  # 自己的结束记号不算在自己的替换域里，但对更外层算
            if v:
                return v
            if stack and not stack[-1]["triple"] and tok.start[0] != stack[-1]["line"]:
                return _cross_line(tok)  # 单引号 f-string 自己跨了行，只可能是替换域把它撑开的
            if stack:
                stack.pop()
            continue
        if not stack:
            continue
        top = stack[-1]
        if t == tokenize.OP:
            if s == "{":
                if top["depth"] == 0:
                    top.update(depth=1, bracket=0, spec=False, spec2=False)
                elif top["spec"] and top["spec2"]:
                    # 格式说明里的替换域自己又带了格式说明、那里面再嵌替换域——嵌了两层（攻击评审抓出；3.11 上是语法错）
                    return (f"f-string 层：第 {tok.start[0]} 行——格式说明里的替换域嵌套了两层"
                            "（3.12 起才放开；先在外面算好）")
                else:
                    top["depth"] += 1  # 嵌套的替换域，或表达式里的花括号
                continue
            if s == "}":
                if top["depth"] > 0:
                    if top["depth"] == 2:
                        top["spec2"] = False  # 格式说明里那个嵌套替换域到此为止
                    top["depth"] -= 1
                    # 闭括号本身也是替换域的一部分。替换域里只有一个从本行开头、下一行才结束的记号时
                    # （跨行的三引号串），前面的记号起点都还在本行，量不出跨行——到闭括号这里才量得出
                    # （独立评审抓出；3.11 上这是语法错、3.12 起才合法）。
                    if not top["triple"] and tok.start[0] != top["line"]:
                        return _cross_line(tok)
                continue
            if top["depth"] >= 1:
                if s in ("(", "["):
                    top["bracket"] += 1
                elif s in (")", "]"):
                    top["bracket"] = max(0, top["bracket"] - 1)
                elif s == ":" and top["bracket"] == 0 and (top["depth"] == 1 or (top["spec"] and top["depth"] == 2)):
                    # 深度 1 上的冒号开的是本层的格式说明；深度 2（格式说明里的嵌套替换域）上的冒号开的是它自己的
                    top["spec" if top["depth"] == 1 else "spec2"] = True  # 那之后是字面文本
                    continue
        v = violation(stack)
        if v:
            return v
    return None


def static_reds(src: str, floor_minor: int, running_minor: int) -> list[str]:
    """静态面在「没有地板解释器」时的近似判决：语法层、f-string 层、编译层。前一层红了，后面的层不再重复报。"""
    out = []
    r = _syntax_layer(src, floor_minor)
    if r:
        out.append(r)
    if not out and running_minor >= 12 > floor_minor:
        r = _fstring_layer(src, floor_minor)
        if r:
            out.append(r)
    if not out:
        r = _compile_layer(src)
        if r:
            out.append(r)
    return out


def read_source(root: Path, rel: str) -> str:
    """解释器自己的读法：剥 BOM、认编码声明。读不了即 FloorError（带文件名）。"""
    try:
        with tokenize.open(str(root / rel)) as f:
            return f.read()
    except (OSError, SyntaxError, ValueError) as e:
        raise FloorError(f"{rel} 读不了：{e}") from e


def approx_static(root: Path, files: list[str], floor_minor: int, running_minor: int) -> list[list[str]]:
    out = []
    for rel in files:
        try:
            src = read_source(root, rel)
        except FloorError as e:
            out.append([rel, f"读不了：{e}"])
            continue
        out += [[rel, msg] for msg in static_reds(src, floor_minor, running_minor)]
    return out


# ---------------------------------------------------------------- 运行面与真解释器
def removed_after(table: dict, key, floor_minor: int) -> int | None:
    """key（模块名 / 接口名 / (包, 子模块)）是不是在地板之后才被删的——是，返回删除它的那个小版本。"""
    return next((v for v in sorted(table) if v > floor_minor and key in table[v]), None)


def stale_removals(floor_minor: int) -> list[int]:
    """已删名单里不高于地板的那些版本。地板抬上去之后那些条目描述的是「地板上本来就没有」，留着会把真红判成未验。"""
    return sorted({v for t in (REMOVED_MODULES, REMOVED_NAMES, REMOVED_SUBMODULES) for v in t if v <= floor_minor})


def find_floor_python(minor: int, path: str | None = None, env: dict | None = None) -> str | None:
    """地板解释器：PYFLOOR_FLOOR_PYTHON 指定的优先，其次 PATH 上的 python3.<小版本>。找不到返回 None。

    明确指定了却不是可执行的文件：判不出（指错了就退 2，不悄悄退成近似）。
    """
    env = dict(os.environ) if env is None else env
    search = env.get("PATH", os.defpath) if path is None else path
    explicit = env.get("PYFLOOR_FLOOR_PYTHON")
    if explicit:
        if not (os.path.isfile(explicit) and os.access(explicit, os.X_OK)):
            raise FloorError(f"PYFLOOR_FLOOR_PYTHON 指的 {explicit} 不是可执行的文件——指错了就判不出，不悄悄退成近似验")
        return explicit
    return shutil.which(f"python3.{minor}", path=search)


def _is_local_module(top: str, root: Path) -> bool:
    """tools/ 顶层的兄弟模块（按「当脚本跑」的搜索路径，脚本目录就是 tools/）。"""
    return (root / "tools" / f"{top}.py").is_file() or (root / "tools" / top / "__init__.py").is_file()


def classify(verdict: dict, root: Path, stdlib: frozenset, floor=(3, 11), running=(3, 11)) -> tuple[str, str]:
    """一次导入的判决 → (过 ok / 红 red / 未验 unverified, 说明)。

    方向看跑它的解释器与地板的新旧：比地板新时，它没有的名字多半地板上也没有（拼错、记错）——红；但地板之后
    才删的旧接口相反，按已删名单判未验。与地板同版（地板解释器自己在跑）时，它没有的就是地板上没有的。
    """
    if verdict.get("rc") == 0:
        return "ok", ""
    typ, name, msg = verdict.get("type"), verdict.get("module"), str(verdict.get("msg", ""))[:200]
    newer = tuple(running) > tuple(floor)
    if typ in ("ModuleNotFoundError", "ImportError"):
        m = IMPORT_FROM_RE.search(msg)
        attr, mod = (m.group(1), m.group(2)) if m else (None, name)
        if not mod:
            return "red", f"导入失败（{typ}）：{msg}"
        top = mod.split(".")[0]
        gone = removed_after(REMOVED_MODULES, top, floor[1])
        if newer and gone:
            # 先于「在不在当前解释器的标准库名单里」判：名单跟着宿主走（3.11 的名单里还有 distutils），这个判决不该跟着变
            return "unverified", f"{top} 是地板之后才从标准库删掉的模块（3.{gone} 起没了）——地板上有，本机这个更新的解释器验不了（不算过）"
        if _is_local_module(top, root):
            return "red", f"导入本仓模块 {mod} 失败——{msg}"
        if top not in stdlib:
            return "unverified", f"环境里没有第三方包 {top}——本件判不了它的地板相容性（不算过）"
        sub = mod.split(".", 1)[1] if "." in mod and not m else None
        gone = removed_after(REMOVED_SUBMODULES, (top, sub), floor[1]) if sub else None
        if newer and gone:
            return "unverified", f"{mod} 是地板之后才删的（3.{gone} 起没了）——地板上有，本机这个更新的解释器验不了（不算过）"
        what = f"{mod}.{attr}" if m else mod
        if newer:
            return "red", f"标准库里没有 {what}——拼错或记错了（比地板新的解释器里都没有，地板上更不会有）"
        return "red", f"地板 3.{floor[1]} 的标准库里没有 {what}——它是地板之后才加的，版本不够地板"
    if typ == "SystemExit":
        return "red", f"导入时自己退出（退出码 {verdict.get('rc')}）"
    if typ == "AttributeError":
        m = ATTR_RE.search(msg)
        gone = removed_after(REMOVED_NAMES, m.group(1), floor[1]) if m else None
        if newer and gone:
            return "unverified", f"{m.group(1)} 是地板之后才删的旧接口（3.{gone} 起没了）——地板上有，本机这个更新的解释器验不了（不算过）"
        tail = ("——比地板新的解释器里都没有的名字，地板上更不会有（地板之后才加的接口在这里导得进、不会报，那是近似验量不出的）"
                if newer else "——地板上就这样，是真的没有")
        return "red", f"AttributeError：{msg}{tail}"
    return "red", f"{typ or '导入失败'}：{msg}"


def _import_one(root: Path, rel: str, stdlib: frozenset, floor, running) -> tuple[str, str]:
    try:
        r = subprocess.run([sys.executable, "-c", BOOT, rel], cwd=str(root),
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=IMPORT_TIMEOUT)
    except subprocess.TimeoutExpired:
        return "red", f"导入超过 {IMPORT_TIMEOUT} 秒没退出"
    if r.returncode != 0:
        tail = (r.stderr or b"").decode("utf-8", "replace").strip().splitlines()
        return "red", f"导入靴自己没跑完（退出码 {r.returncode}）" + (f"——{tail[-1][:160]}" if tail else "")
    out = (r.stdout or b"").decode("utf-8", "replace").strip().splitlines()
    try:
        verdict = json.loads(out[-1]) if out else {}
    except ValueError:
        verdict = {}
    if not isinstance(verdict, dict) or "rc" not in verdict:
        return "red", "导入靴没给出判决"
    status, msg = classify(verdict, root, stdlib, floor, running)
    if status == "red":
        tail = (r.stderr or b"").decode("utf-8", "replace").strip().splitlines()
        if tail:
            msg = f"{msg}｜{tail[-1][:160]}"
    return status, msg


def stdlib_names(extra=frozenset()) -> frozenset:
    """标准库模块名的参照——当前解释器的名单（不低于地板时它包含地板那一代的全部）与调用方给的取并集。"""
    return frozenset(getattr(sys, "stdlib_module_names", ())) | frozenset(extra)


def probe(root: Path, files: list[str], tools: list[str], floor=(3, 11), stdlib_extra=frozenset()) -> dict:
    """用「当前这个解释器」跑静态面（逐件 compile）与运行面（逐件导入）。给主口与自检共用。

    stdlib_extra：调用方（通常是更新的解释器）知道的标准库名单，与本解释器的取并集——本件被一个较旧的
    解释器当探针跑时，它的名单里没有地板之后才进标准库的模块（3.14 的 annotationlib 一类），只看它自己
    会把「地板上没有的标准库模块」误判成第三方包、归「未验」而不是红（独立评审抓出）。
    """
    static = []
    for rel in files:
        try:
            src_text = read_source(root, rel)
        except FloorError as e:
            static.append([rel, str(e)])
            continue
        r = _compile_layer(src_text)
        if r:
            static.append([rel, r])
    std = stdlib_names(stdlib_extra)
    running = tuple(sys.version_info[:2])
    dynamic = []
    for rel in tools:
        status, msg = _import_one(root, rel, std, floor, running)
        if status != "ok":
            dynamic.append([rel, status, msg])
    return {"version": list(sys.version_info[:3]), "interpreter": sys.version.split()[0], "static": static, "dynamic": dynamic}


def run_probe(interpreter: str, root: Path, files: list[str], tools: list[str], floor) -> dict:
    """起一个子进程，让「别的解释器」用它自己跑 probe（同一个文件、同一个入口 --_probe）。它报的版本必须就是地板。"""
    payload = json.dumps({"files": files, "tools": tools, "floor": list(floor), "stdlib": sorted(getattr(sys, "stdlib_module_names", ()))})
    try:
        r = subprocess.run([interpreter, str(Path(__file__).resolve()), "--_probe"], input=payload,
                           cwd=str(root), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=1800)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise FloorError(f"地板解释器 {interpreter} 起不来或跑不完：{e}") from e
    if r.returncode != 0:
        raise FloorError(f"地板解释器 {interpreter} 跑不了本件的 --_probe（退出码 {r.returncode}）：{r.stderr.strip()[-200:]}")
    fl = json.loads(r.stdout)
    ensure_floor_version(fl.get("version"), floor, interpreter)
    return fl


# ---------------------------------------------------------------- 主口
def decide(cur: dict, fl: dict | None, approx: list, floor, floor_python: str | None, why_no_floor: str) -> dict:
    """把探针的读数合成判决。fl 是地板解释器那一趟的读数（None = 它不在席）；approx 是近似静态面的读数。

    地板解释器在席时它就是地板：静态面与运行面以它为准，当前解释器那一趟的读数只进注（它比地板新，跑不了
    未必是地板的事）。不在席时静态面取近似，运行面只有当前解释器那一趟。
    """
    reds: list[list] = []
    unverified: list[list] = []
    notes: list[str] = []
    host_reds = [[rel, msg] for rel, msg in cur["static"]] + [[rel, msg] for rel, st, msg in cur["dynamic"] if st == "red"]
    host_unverified = [[rel, msg] for rel, st, msg in cur["dynamic"] if st == "unverified"]
    if fl is not None:
        reds += [[rel, "静态面（地板解释器）", msg] for rel, msg in fl["static"]]
        reds += [[rel, "运行面（地板解释器）", msg] for rel, st, msg in fl["dynamic"] if st == "red"]
        unverified += [[rel, f"地板解释器 {fl['interpreter']}", msg] for rel, st, msg in fl["dynamic"] if st == "unverified"]
        notes.append(f"全验：地板解释器 {floor_python}（{fl['interpreter']}）——静态面与运行面都在它上面验")
        if host_reds:
            notes.append(f"当前解释器 {cur['interpreter']} 上另有 {len(host_reds)} 件跑不了（地板上过得了就不算红；多半是新解释器删了旧接口）："
                         + "、".join(sorted({rel for rel, _ in host_reds})))
    else:
        reds += [[rel, "运行面（当前解释器）", msg] for rel, st, msg in cur["dynamic"] if st == "red"]
        reds += [[rel, "静态面（近似）", msg] for rel, msg in approx]
        notes.append(f"近似验：{why_no_floor}——静态面是三层近似（语法层按地板的文法、f-string 层、编译层按当前解释器），"
                     f"运行面只在当前解释器 {cur['interpreter']} 上验过；装上 python3.{floor[1]} 后本件自动改成全验")
        notes.append("近似验量不出的两样：① 地板之后才进标准库的模块、才加的接口（当前解释器里导得进，地板上没有）；"
                     "② 当前解释器不低于 3.14 时注解是惰性求值的——3.11 上导入即炸的未定义注解名，这里看得见它导得进")
    unverified += [[rel, f"当前解释器 {cur['interpreter']}", msg] for rel, msg in host_unverified]
    return {"reds": sorted(reds), "unverified": sorted(unverified), "notes": notes, "fully_verified": fl is not None}


def check(root: Path) -> dict:
    """执法：活树过一遍。→ 判决（reds 非空即有红）。判不出抛 FloorError。"""
    floor = read_floor(root)
    ensure_host_at_floor(sys.version_info, floor)
    files = tracked_python(root)
    tools = [p for p in files if p.startswith("tools/") and p.count("/") == 1]
    cur = probe(root, files, tools, floor)
    floor_python = find_floor_python(floor[1])
    fl, approx, why = None, [], ""
    if floor_python:
        fl = run_probe(floor_python, root, files, tools, floor)
    else:
        approx = approx_static(root, files, floor[1], sys.version_info.minor)
        why = f"PATH 上没有 python3.{floor[1]}，也没设 PYFLOOR_FLOOR_PYTHON"
    res = decide(cur, fl, approx, floor, floor_python, why)
    res.update(floor=f"{floor[0]}.{floor[1]}", running=cur["interpreter"], floor_python=floor_python,
               files=len(files), tools=len(tools))
    return res


def print_report(res: dict) -> None:
    print(f"pyfloor: 地板 python3 >= {res['floor']}（单源 {FLOOR_FILE}）；被检面 {res['files']} 个 .py，其中 tools/ 顶层 {res['tools']} 个过运行面")
    for n in res["notes"]:
        print(f"pyfloor: 注——{n}")
    for rel, layer, msg in res["reds"]:
        print(f"pyfloor: 红——{layer}｜{rel}｜{msg}")
    if res["unverified"]:
        print(f"pyfloor: 未验——{len(res['unverified'])} 件（环境缺第三方包或地板之后才删的旧接口，不是地板的事；不算过）："
              + "、".join(sorted({r[0] for r in res['unverified']})))
    print(f"pyfloor: {'FAIL（' + str(len(res['reds'])) + ' 项红）' if res['reds'] else 'PASS（' + ('全验' if res['fully_verified'] else '近似验') + '）'}")


# ---------------------------------------------------------------- 自检
def selftest(root: Path, base: Path) -> int:
    fails: list[str] = []
    passed = 0

    def leg(label: str, cond: bool, detail: str = "") -> None:
        nonlocal passed
        if cond:
            passed += 1
        else:
            fails.append(f"{label}——{detail}" if detail else label)

    run_minor = sys.version_info.minor

    # S1 地板单源的读法
    leg("S1 读得出地板", parse_floor('set -u\nFLOOR_PY="3.11"\nfails=0\n') == (3, 11))
    for bad, why in (
        ('set -u\n', "没有赋值"),
        ('FLOOR_PY="3"\n', "没有小版本"),
        ('FLOOR_PY="3.11"\nFLOOR_PY="3.12"\n', "两处赋值"),
        ('# FLOOR_PY="3.11"\n', "只在注释里"),
        ('FLOOR_PY=3.11\n', "没加引号"),
        ('FLOOR_PY="4.0"\n', "主版本不是 3"),
    ):
        try:
            parse_floor(bad)
            leg(f"S1 读不出即拒：{why}", False, "放行了")
        except FloorError:
            leg(f"S1 读不出即拒：{why}", True)

    # S2 f-string 层：哪些写法在地板上过不去——期望值由真解释器量出（3.9 / 3.10 / 3.11 / 3.12 / 3.14
    #    各 compile 一遍），不凭印象。量出来有两处与直觉相反：三引号 f-string 的替换域里出现单个同类引号、
    #    三引号 f-string 的替换域跨行，一直合法——所以都在「不误报」那组里。
    if run_minor >= 12:
        over_floor = [
            ('x = f"{re.search(r"\\d+", s)}"\n', "替换域里的字符串带反斜杠"),
            ("x = f\"{'\\\\n'}\"\n", "替换域里的普通字符串带反斜杠"),
            ('x = f"{"a"}"\n', "替换域里嵌同类引号"),
            ('x = f"{f"{x}"}"\n', "嵌套 f-string 用同一种引号"),
            ('x = f"{\n    x}"\n', "替换域跨行"),
            ('x = f"{x  # 注释\n}"\n', "替换域里有注释"),
            ('x = f"{d["k"]}"\n', "下标用同类引号"),
            ("x = rf\"{'\\\\n'}\"\n", "raw f-string 的替换域里带反斜杠"),
            ("x = f\"{(lambda: '\\\\n')()}\"\n", "替换域里的 lambda 带反斜杠"),
            ('x = f"{"a" "b"}"\n', "替换域里隐式拼接（同类引号）"),
            ('x = f"{f\'it"s\'}"\n', "外层引号出现在里层 f-string 的字面部分"),
            # 下面两条是真换行（不是反斜杠加 n）：替换域里只有一个从本行开头、下一行才结束的记号时，前面的
            # 记号起点都还在本行，到闭括号才量得出跨行。独立评审抓出的漏判；原先这里写的是反斜杠加 n，
            # 被反斜杠那一条规则红掉，腿绿得不对。
            ("x = f\"{x + '''\nfoo'''}\"\n", "单引号 f-string 的替换域里一个从本行开头、下一行才结束的三引号串"),
            ("x = f\"{x + \"\"\"\nfoo\"\"\"}\"\n", "同形，双引号的三引号串"),
            ('x = f"{x:{"k"}}"\n', "格式说明里嵌套的替换域用了同类引号"),
            # 格式说明里的替换域自己又带格式说明、里面再嵌替换域（攻击评审抓出的漏判；3.11 上是语法错）
            ('x = f"{x:{y:{z}}}"\n', "格式说明里的替换域嵌套两层"),
            ("x = f\"{x:{f'{y}':>{w}}}\"\n", "格式说明里嵌套 f-string、它自己的格式说明里再嵌替换域"),
            ('x = f"{x:{y:{z}}:{w}}"\n', "格式说明里两个嵌套替换域、其中一个再嵌一层"),
            # 下面两条只有「注释」那一条规则咬得住：三引号的替换域本来就许跨行，没有注释规则就会放过
            ('x = f"""{x  # 注释\n}"""\n', "三引号 f-string 的替换域里有注释"),
            ('x = f"""{x:{y  # 注释\n}}"""\n', "三引号 f-string 格式说明的替换域里有注释"),
        ]
        always_fine = [
            ('x = f"{a}\\n"\n', "字面部分有反斜杠"),
            ('x = f"""{"a"}"""\n', "三引号 f-string 的替换域里出现单个同类引号"),
            ("x = f'{f\"{x}\"}'\n", "嵌套 f-string 用另一种引号"),
            ("x = f\"{f'{y}' if z else w}\"\n", "条件表达式里嵌另一种引号的 f-string"),
            ("x = f\"{ {'k': 1}['k'] }\"\n", "同类引号包字典"),
            ('x = rf"{x}\\n"\n', "raw f-string 的字面部分带反斜杠"),
            ('x = f"{x!r:>10}"\n', "带格式说明"),
            ('x = f"""{x\n}"""\n', "三引号 f-string 的替换域跨行"),
            ('x = f"{f\'\'\'{x}\'\'\'}"\n', "替换域里嵌三引号 f-string（另一种引号）"),
            ('x = "a" + f\'{b}\' + "{"\n', "f-string 之外的引号"),
            ('x = f"{{}}"\n', "转义的花括号"),
            ('x = f"it\\"s {x}"\n', "字面部分用反斜杠转义同类引号"),
            ('x = f"{x:\\n}"\n', "格式说明里的反斜杠"),
            ('x = f"{x:>{w}}"\n', "格式说明里嵌套另一种引号的替换域"),
            ('x = f"{a[1]:>{w}}"\n', "带下标的表达式后接格式说明"),
            ('x = f"{ {1: 2}[1] }"\n', "字典字面量里的冒号不是格式说明"),
            ('x = f"{(lambda: 1)()}"\n', "圆括号里 lambda 的冒号不是格式说明"),
            ('x = f"{s[1:3]}"\n', "切片的冒号不是格式说明"),
            ('x = f"{(n := 5)}"\n', "海象赋值"),
            # 格式说明里只嵌一层的三种形（3.11 上都合法——量过）：表达式里的花括号、lambda 的冒号、条件表达式
            ('x = f"{x:{ {1: 2}[1] }}"\n', "格式说明里的替换域表达式带花括号"),
            ('x = f"{x:{(lambda: 1)()}}"\n', "格式说明里的替换域表达式带 lambda"),
            ('x = f"{x:{y if z else w}}"\n', "格式说明里的替换域表达式带条件表达式"),
            ('x = f"{x:{{{1, 2}}}}"\n', "格式说明里的替换域表达式是集合字面量"),
            ("x = f\"{x:{f'{y}'}}\"\n", "格式说明里嵌套另一种引号的 f-string"),
        ]
        for src, why in over_floor:
            reds = [m for m in static_reds(src, 11, run_minor) if "f-string" in m]
            leg(f"S2 必红：{why}", len(reds) == 1, f"报了 {reds}")
        for src, why in always_fine:
            reds = static_reds(src, 11, run_minor)
            leg(f"S2 不误报：{why}", reds == [], f"报了 {reds}")
        leg("S2 地板 3.12 时 f-string 层不报", static_reds('x = f"{f"{x}"}"\n', 12, run_minor) == [])
    else:
        print(f"pyfloor 自检: 注——当前解释器 {sys.version.split()[0]} 不认 FSTRING_* 记号，S2 的 f-string 层腿由语法层代判")

    # S3 语法层与编译层：按地板的文法解析、再按当前解释器 compile
    match_stmt = "match x:\n    case 1:\n        pass\n"
    star = "try:\n    pass\nexcept* Exception:\n    pass\n"
    type_alias = "type Alias = int\n"
    generic_def = "def f[T](x):\n    return x\n"
    leg("S3 match 在地板 3.9 上必红", static_reds(match_stmt, 9, run_minor) != [])
    leg("S3 except* 在地板 3.10 上必红", static_reds(star, 10, run_minor) != [])
    leg("S3 type 语句在地板 3.11 上必红", static_reds(type_alias, 11, run_minor) != [])
    leg("S3 泛型参数在地板 3.11 上必红", static_reds(generic_def, 11, run_minor) != [])
    leg("S3 match 在地板 3.11 上不红", static_reds(match_stmt, 11, run_minor) == [])
    leg("S3 except* 在地板 3.11 上不红", static_reds(star, 11, run_minor) == [])
    leg("S3 普通代码不红", static_reds("def g(a, /, b):\n    return [y := a]\n", 11, run_minor) == [])
    if run_minor >= 12:
        # f-string 的放开不归语法层管（归 S2 那一层）——钉住这个界，免得哪天以为可以撤掉那一层。
        # 样例必须是真的越界写法，否则这条断言永真。
        got = static_reds('x = f"{len("\\n")}"\n', 11, run_minor)
        leg("S3 语法层不管 f-string 的反斜杠", len(got) == 1 and "f-string 层" in got[0] and "语法层" not in got[0], f"报了 {got}")
    else:
        print("pyfloor 自检: 注——当前解释器是 3.11：f-string 的放开在它那里本来就是语法错，S3 的「语法层不管 f-string」一条量不出，跳过")
    # 编译层：文法过得去、符号表阶段过不去的错——ast.parse 不报，只有 compile 报（攻击评审：12 种此前全放过）
    for src, why in (
        ("def f():\n    nonlocal x\n", "函数里的 nonlocal 没有可绑的名字"),
        ("return 1\n", "函数外有 return"),
        ("def f(a, a):\n    pass\n", "参数重名"),
        ("x = 1\nnonlocal x\n", "模块级的 nonlocal"),
        ("def f():\n    x = 1\n    global x\n", "先赋值后声明 global"),
        ("def f():\n    from os import *\n", "函数里 import *"),
        ("def f(x):\n    nonlocal x\n", "参数又声明成 nonlocal"),
        ("class C:\n    x = 1\n    def f(self):\n        nonlocal x\n", "类体里的名字又声明成 nonlocal"),
        ("def f(*x, **x):\n    pass\n", "星号参数重名"),
    ):
        reds = static_reds(src, 11, run_minor)
        leg(f"S3 {why}必红（编译层）", len(reds) == 1 and "编译层" in reds[0], f"报了 {reds}")
    # 4300 位的帽子是 3.11 才有的（3.9 上没有——所以在低于地板的解释器上量这个不算数）
    leg("S3 五千位的整数字面量必红", len(static_reds("x = " + "1" * 5000 + "\n", 11, run_minor)) == 1)
    reds = static_reds("x = 1\x00\n", 11, run_minor)
    leg("S3 含 NUL 字节的源码必红、不说成判不出", len(reds) == 1 and "null bytes" in reds[0], f"报了 {reds}")

    # S4 运行面的判决三分与方向：过 / 红 / 未验
    std = stdlib_names()
    fake = Path("/nonexistent-root")
    newer = {"floor": (3, 11), "running": (3, 14)}   # 当前解释器比地板新
    same = {"floor": (3, 11), "running": (3, 11)}    # 地板解释器自己在跑
    for verdict, want, why in (
        ({"rc": 0}, "ok", "导入即完"),
        ({"rc": 1, "type": "RuntimeError", "msg": "导入即炸", "module": None}, "red", "导入时抛异常"),
        ({"rc": 1, "type": "SystemExit", "msg": "None", "module": None}, "red", "导入时自己退出"),
        ({"rc": 1, "type": "ModuleNotFoundError", "msg": "No module named 'fontTools'", "module": "fontTools"}, "unverified", "缺第三方包"),
        ({"rc": 1, "type": "ModuleNotFoundError", "msg": "No module named 'zzz_no_such_pkg.x'", "module": "zzz_no_such_pkg.x"}, "unverified", "缺第三方包子模块"),
        ({"rc": 1, "type": "SyntaxError", "msg": "invalid syntax", "module": None}, "red", "语法错"),
        ({"rc": 1, "type": "ModuleNotFoundError", "msg": "No module named 'os.pathx'", "module": "os.pathx"}, "red", "标准库包里没有的子模块（拼错）"),
        ({"rc": 1, "type": "AttributeError", "msg": "module 'os' has no attribute 'pathx'", "module": None}, "red", "标准库模块上没有的属性（拼错）"),
        ({"rc": 1, "type": "ImportError", "msg": "cannot import name 'zzz_no_such' from 'typing' (/x/typing.py)", "module": "typing"}, "red", "标准库包里 from 不到的名字（拼错）"),
        ({"rc": 1, "type": "ModuleNotFoundError", "msg": "No module named 'typing.io'; 'typing' is not a package", "module": "typing.io"}, "unverified", "地板之后才删的子模块（typing.io）"),
        ({"rc": 1, "type": "ModuleNotFoundError", "msg": "No module named 'distutils'", "module": "distutils"}, "unverified", "地板之后才删的模块（distutils）"),
        ({"rc": 1, "type": "AttributeError", "msg": "type object 'TestCase' has no attribute 'assertEquals'", "module": None}, "unverified", "地板之后才删的旧接口（属性）"),
        ({"rc": 1, "type": "AttributeError", "msg": "module 'unittest' has no attribute 'makeSuite'", "module": None}, "unverified", "地板之后才删的旧接口（模块级函数）"),
    ):
        got = classify(verdict, fake, std, **newer)
        # 缺第三方包与「地板之后才删的模块」判决一样、话必须不一样：前者是环境的事，后者说明方向
        word = "地板之后才" if "地板之后才删" in why else ""
        leg(f"S4 {want}：{why}", got[0] == want and word in got[1], f"判成 {got}")
    # 同是「没有」，在地板解释器上就是地板上真没有：红，且话里说的是地板之后才加的
    for verdict, why, word in (
        ({"rc": 1, "type": "ImportError", "msg": "cannot import name 'override' from 'typing' (/usr/lib/python3.11/typing.py)", "module": "typing"}, "地板之后才加的接口（typing.override）", "版本不够地板"),
        ({"rc": 1, "type": "ModuleNotFoundError", "msg": "No module named 'tomllib'", "module": "tomllib"}, "标准库模块整个没有", "版本不够地板"),
        ({"rc": 1, "type": "AttributeError", "msg": "module 'itertools' has no attribute 'batched'", "module": None}, "地板之后才加的属性（itertools.batched）", "是真的没有"),
    ):
        got = classify(verdict, fake, stdlib_names(frozenset({"tomllib", "itertools", "typing"})), **same)
        leg(f"S4 red：地板解释器上没有的就是地板上没有——{why}", got[0] == "red" and word in got[1] and "拼错" not in got[1], f"判成 {got}")
    got = classify({"rc": 1, "type": "AttributeError", "msg": "type object 'TestCase' has no attribute 'assertEquals'", "module": None}, fake, std, floor=(3, 12), running=(3, 14))
    leg("S4 地板抬到 3.12 后 assertEquals 不再算「地板之后才删」——红", got[0] == "red", f"判成 {got}")
    leg("S4 已删名单里没有地板那一代及之前的条目（地板抬过谁，谁的条目就要剪）", stale_removals(11) == [] and stale_removals(12) == [12],
        f"地板 3.11：{stale_removals(11)}；地板 3.12：{stale_removals(12)}")
    with tempfile.TemporaryDirectory() as td:
        tdp = Path(td)
        (tdp / "tools").mkdir()
        got = classify({"rc": 1, "type": "ModuleNotFoundError", "msg": "No module named 'helper_mod'", "module": "helper_mod"}, tdp, std, **newer)
        leg("S4 工具目录里没有这个兄弟模块时不算本仓模块", got[0] == "unverified", f"判成 {got}")
        (tdp / "tools" / "helper_mod.py").write_text("K = 7\n", encoding="utf-8")
        got = classify({"rc": 1, "type": "ModuleNotFoundError", "msg": "No module named 'helper_mod'", "module": "helper_mod"}, tdp, std, **newer)
        leg("S4 red：导入本仓模块失败（兄弟模块在、导不进就是真坏）", got[0] == "red" and "本仓模块" in got[1], f"判成 {got}")

    # S5 运行面端到端：按「当脚本跑」的读法导入
    with tempfile.TemporaryDirectory() as td:
        tdp = Path(td)
        (tdp / "tools").mkdir()
        (tdp / "tools" / "good.py").write_text("import sys\nif __name__ == '__main__':\n    sys.exit(3)\n", encoding="utf-8")
        (tdp / "tools" / "helper_mod.py").write_text("K = 7\n", encoding="utf-8")
        (tdp / "tools" / "imports_sibling.py").write_text("from helper_mod import K\nassert K == 7\n", encoding="utf-8")
        (tdp / "tools" / "bad.py").write_text("raise RuntimeError('导入即炸')\n", encoding="utf-8")
        (tdp / "tools" / "below.py").write_text("import sys\nprint('x: 需要 Python >= 3.11', file=sys.stderr)\nsys.exit(1)\n", encoding="utf-8")
        (tdp / "tools" / "noisy.py").write_text("print('被导入时往 stdout 打了一行')\n", encoding="utf-8")
        (tdp / "tools" / "needs_pkg.py").write_text("import zzz_no_such_pkg\n", encoding="utf-8")
        (tdp / "sub").mkdir()
        (tdp / "sub" / "x.py").write_bytes(b"\xef\xbb\xbfK = 1\n")  # 开头是真 BOM 的三个字节
        (tdp / "sub" / "y.py").write_text("def broken(:\n", encoding="utf-8")
        (tdp / "sub" / "z.py").write_bytes(b"K = 1\x00\n")  # 含 NUL 字节
        res = probe(tdp, ["tools/good.py", "sub/x.py", "sub/y.py", "sub/z.py", "sub/missing.py"],
                    ["tools/good.py", "tools/imports_sibling.py", "tools/bad.py", "tools/below.py", "tools/noisy.py", "tools/needs_pkg.py"])
        dyn = {rel: (st, msg) for rel, st, msg in res["dynamic"]}
        leg("S5 好件导得入（不进 main）", "tools/good.py" not in dyn, repr(res["dynamic"]))
        leg("S5 导入同目录的兄弟模块找得到", "tools/imports_sibling.py" not in dyn, repr(res["dynamic"]))
        leg("S5 被导入件往 stdout 打字不冲判决", "tools/noisy.py" not in dyn, repr(res["dynamic"]))
        leg("S5 导入即炸算红且带上原因", dyn.get("tools/bad.py", ("", ""))[0] == "red" and "导入即炸" in dyn["tools/bad.py"][1], repr(res["dynamic"]))
        leg("S5 低于地板自己退出的算红、带上它自己的提示", dyn.get("tools/below.py", ("", ""))[0] == "red" and "3.11" in dyn["tools/below.py"][1], repr(res["dynamic"]))
        leg("S5 缺第三方包算未验", dyn.get("tools/needs_pkg.py", ("", ""))[0] == "unverified", repr(res["dynamic"]))
        stat = {rel: msg for rel, msg in res["static"]}
        leg("S5 静态面：带 BOM 的文件不误报", "sub/x.py" not in stat, repr(res["static"]))
        leg("S5 静态面：语法错算红", "sub/y.py" in stat and "编译" in stat["sub/y.py"], repr(res["static"]))
        leg("S5 静态面：含 NUL 字节的算红", "sub/z.py" in stat and "null bytes" in stat["sub/z.py"], repr(res["static"]))
        leg("S5 静态面：读不了的文件算红不吞", "sub/missing.py" in stat, repr(res["static"]))
        leg("S5 探针报自己的版本", res["version"] == list(sys.version_info[:3]), repr(res["version"]))

    # S6 地板解释器的发现与身份
    with tempfile.TemporaryDirectory() as td:
        binp = Path(td)
        exe = binp / "python3.11"
        exe.write_text("#!/bin/sh\necho 3.11\n", encoding="utf-8")
        exe.chmod(0o755)
        empty = {"PATH": ""}
        leg("S6 PATH 上有 python3.<地板> 就认", find_floor_python(11, env=dict(empty, PATH=str(binp))) is not None)
        leg("S6 没有就说没有", find_floor_python(11, env=empty) is None)
        leg("S6 版本号对不上就不认", find_floor_python(12, env=dict(empty, PATH=str(binp))) is None)
        leg("S6 PYFLOOR_FLOOR_PYTHON 指定的优先", find_floor_python(11, env=dict(empty, PATH=str(binp), PYFLOOR_FLOOR_PYTHON=str(exe))) == str(exe))
        try:
            find_floor_python(11, env=dict(empty, PYFLOOR_FLOOR_PYTHON="/nonexistent/python3.11"))
            leg("S6 PYFLOOR_FLOOR_PYTHON 指了个不存在的不悄悄退成近似（判不出）", False, "放行了")
        except FloorError as e:
            leg("S6 PYFLOOR_FLOOR_PYTHON 指了个不存在的不悄悄退成近似（判不出）", "不是可执行的文件" in str(e), str(e))
    for version, floor, raises, why in (((3, 9, 6, "final", 0), (3, 11), True, "3.9.6 对地板 3.11"),
                                        ((3, 11, 0, "final", 0), (3, 11), False, "恰是地板"),
                                        ((3, 12, 8, "final", 0), (3, 11), False, "比地板新")):
        try:
            ensure_host_at_floor(version, floor)
            leg(f"S6 低于地板的解释器即拒：{why}{'退 2' if raises else '放行'}", not raises, "拒了")
        except FloorError as e:
            leg(f"S6 低于地板的解释器即拒：{why}{'退 2' if raises else '放行'}", raises and "低于地板" in str(e), str(e))
    for version, raises, why in (((3, 11, 18, "final", 0), False, "恰是地板"), ((3, 14, 6, "final", 0), True, "3.14 冒充 3.11"),
                                 ((3, 11, 0), False, "只报到小版本"), (None, True, "没报版本")):
        try:
            ensure_floor_version(version, (3, 11), "/x/python3.11")
            leg(f"S6 地板解释器报的版本不是地板即拒：{why}", not raises, "放行了")
        except FloorError as e:
            leg(f"S6 地板解释器报的版本不是地板即拒：{why}", raises and "冒充" in str(e), str(e))

    # S7 git 不可用即判不出（不当成空集放行，也不崩）——三种：不在 git 仓里、git 不在、落在外层仓的子目录里
    with tempfile.TemporaryDirectory() as td:
        try:
            tracked_python(Path(td))
            leg("S7 不在 git 仓里即判不出", False, "放行了")
        except FloorError:
            leg("S7 不在 git 仓里即判不出", True)
        outer = Path(td) / "outer"
        outer.mkdir()
        r = subprocess.run(["git", "-C", str(outer), "-c", "core.hooksPath=/dev/null", "init", "-q"],
                           env=dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_SYSTEM="/dev/null"), capture_output=True)
        (outer / "sub").mkdir()
        (outer / "sub" / "x.py").write_text("K = 1\n", encoding="utf-8")
        if r.returncode != 0:
            print("pyfloor 自检: 注——这台机器上 git init 起不了仓，「落在外层仓的子目录」一条跳过")
        else:
            try:
                got = tracked_python(outer / "sub")
                leg("S7 落在外层仓里的子目录不算仓顶层", False, f"放行了，拿到 {got}")
            except FloorError as e:
                leg("S7 落在外层仓里的子目录不算仓顶层", "不是 git 仓的顶层" in str(e), str(e))
    saved_path = os.environ.get("PATH")
    os.environ["PATH"] = ""
    try:
        try:
            tracked_python(Path(td))
            leg("S7 git 不在也判不出", False, "放行了")
        except FloorError as e:
            leg("S7 git 不在也判不出", "找不到 git" in str(e), str(e))
        except Exception as e:  # noqa: BLE001
            leg("S7 git 不在也判不出", False, f"崩了：{type(e).__name__} {e}")
    finally:
        if saved_path is not None:
            os.environ["PATH"] = saved_path

    # S9 执法口的退出码——起真子进程跑本件的口（经过 main，不经过函数），在一棵缩小的 git 树上：
    #    把执法口改哑（有红也退 0）只有拿子进程的退出码量才看得出；tools/ 子目录里的脚本只过静态面这类
    #    「被检面怎么分」的事，也只有经过 check() 才看得出。被 S9 起的子进程跑的那份副本的自检里又有 S9——
    #    用环境变量叫它不再往下起。
    if os.environ.get(ENTRY_CHILD) == "1":
        print("pyfloor 自检: 注——本进程是 S9 起的子进程：不再往下起 S9")
    else:
        try:
            entry_legs(base, leg)
        except Exception as e:  # noqa: BLE001 —— 台子自己炸了算这一组红，说清楚是哪
            leg("S9 执法口的台子", False, f"{type(e).__name__} {e}")

    # S10 合成判决：探针的读数怎么合成红、未验与注——地板解释器在席与不在席两种。读数是捏的（不依赖这台机器上
    #     有没有 python3.11），所以「在席」那一半在哪台机器上都量得出。
    cur_bad = {"version": [3, 14, 6], "interpreter": "3.14.6", "static": [["a.py", "宿主机上编译不过"]],
               "dynamic": [["t.py", "red", "宿主机上导不进"], ["u.py", "unverified", "缺第三方包"]]}
    fl_ok = {"version": [3, 11, 18], "interpreter": "3.11.18", "static": [], "dynamic": [["u.py", "unverified", "缺第三方包"]]}
    fl_bad = {"version": [3, 11, 18], "interpreter": "3.11.18", "static": [["b.py", "地板上编译不过"]], "dynamic": [["t.py", "red", "地板上导不进"]]}
    full = decide(cur_bad, fl_ok, [["c.py", "近似的红"]], (3, 11), "/x/python3.11", "不该出现")
    leg("S10 地板解释器在席：全验", full["fully_verified"] and "全验" in full["notes"][0] and not any("近似" in n for n in full["notes"]), repr(full["notes"]))
    leg("S10 地板解释器在席：当前解释器上的红只进注、不算红",
        full["reds"] == [] and any("当前解释器 3.14.6 上另有 2 件跑不了" in n for n in full["notes"])
        and "a.py" in "".join(full["notes"]) and "t.py" in "".join(full["notes"]), repr(full))
    leg("S10 地板解释器在席：未验两边各记一笔", sorted(r[0] for r in full["unverified"]) == ["u.py", "u.py"], repr(full["unverified"]))
    full_bad = decide(cur_bad, fl_bad, [["c.py", "近似的红"]], (3, 11), "/x/python3.11", "不该出现")
    leg("S10 地板解释器在席：它报的红才是红（近似的读数不用）",
        [[r[0], r[1]] for r in full_bad["reds"]] == [["b.py", "静态面（地板解释器）"], ["t.py", "运行面（地板解释器）"]], repr(full_bad["reds"]))
    approx_only = decide(cur_bad, None, [["c.py", "近似的红"]], (3, 11), None, "PATH 上没有 python3.11")
    leg("S10 地板解释器不在席：近似验，近似的红与当前解释器的红都是红",
        not approx_only["fully_verified"] and [[r[0], r[1]] for r in approx_only["reds"]] == [["c.py", "静态面（近似）"], ["t.py", "运行面（当前解释器）"]], repr(approx_only["reds"]))
    leg("S10 地板解释器不在席：注里写明是近似验、装上哪个版本全验、量不出什么",
        "近似验" in approx_only["notes"][0] and "python3.11" in approx_only["notes"][0] and any("惰性求值" in n for n in approx_only["notes"]), repr(approx_only["notes"]))

    # S8 活树：现在就该过。这一腿让「接线行被执行」等于「活树被执法」。
    if CHILD:
        print("pyfloor 自检: 注——在外部突变台的子进程里（MUTBENCH_CHILD）：S8 活树那一腿跳过")
    else:
        try:
            live = check(root)
        except FloorError as e:
            leg("S8 活树判得出", False, str(e))
        else:
            leg("S8 活树零红", live["reds"] == [], "; ".join(f"{a}｜{b}｜{c}" for a, b, c in live["reds"][:4]))
            leg("S8 活树被检面非空", live["files"] > 0 and live["tools"] > 0, f"{live['files']} / {live['tools']}")
            if live["fully_verified"]:
                leg("S8 地板解释器在席时零未验", live["unverified"] == [], "; ".join("｜".join(u) for u in live["unverified"][:4]))
            print(f"pyfloor 自检: 注——{live['notes'][0]}")

    print(f"\npyfloor selftest: {'PASS' if not fails else 'FAIL'}（{passed} passed / {len(fails)} failed）")
    for f in fails:
        print(f"  FAIL: {f}")
    return 1 if fails else 0


def entry_legs(base: Path, leg) -> None:
    """S9 的主体（selftest 调）。base 是自检的临时根；leg 是记腿的闭包。"""
    tree = base / "s9"
    (tree / "tools").mkdir(parents=True)
    (tree / "sub").mkdir()
    (tree / "tools" / "pyfloor.py").write_text(Path(__file__).resolve().read_text(encoding="utf-8"), encoding="utf-8")

    def git(*args):
        r = subprocess.run(["git", "-C", str(tree), "-c", "core.hooksPath=/dev/null", *args], capture_output=True, text=True,
                           env=dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_SYSTEM="/dev/null"))
        if r.returncode != 0:
            raise RuntimeError(f"git {' '.join(args)} 失败：{(r.stderr or '').strip()[-160:]}")

    def put(rel: str, text: str | None):
        p = tree / rel
        if text is None:
            p.unlink()
        else:
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text, encoding="utf-8")
        git("add", "-A")

    def run(*argv, interpreter=None):
        # 子进程不继承 MUTBENCH_CHILD：这里要量的是工具原样的执法口（外部突变台的瘦身模式只该管本进程这一层）
        child_env = {k: v for k, v in os.environ.items() if k != "MUTBENCH_CHILD"}
        r = subprocess.run([interpreter or sys.executable, str(tree / "tools" / "pyfloor.py"), *argv], cwd=str(tree),
                           capture_output=True, text=True, timeout=300, env=dict(child_env, **{ENTRY_CHILD: "1"}))
        return r.returncode, (r.stdout or "") + (r.stderr or "")

    git("init", "-q")
    put("tools/floor-check.sh", 'set -u\nFLOOR_PY="3.11"\nfails=0\n')
    put("tools/good.py", "K = 1\n")
    put("sub/good.py", "K = 2\n")
    rc, out = run()
    leg("S9 执法口：相符退 0", rc == 0 and "pyfloor: PASS" in out, f"rc={rc} {out.strip()[-200:]}")
    put("sub/bad.py", "type Alias = int\n")
    rc, out = run()
    leg("S9 执法口：比地板新的文法退 1 且点名哪一件、哪一层", rc == 1 and "pyfloor: 红" in out and "sub/bad.py" in out and "语法层" in out, f"rc={rc} {out.strip()[-200:]}")
    rc, out = run("--json")
    try:
        doc = json.loads(out)
    except ValueError:
        doc = {"reds": [], "raw": out[-200:]}
    # 不预设这一趟是近似验：地板解释器在席的机器上它是全验（Linux Debian 12 的真 3.11 抓出）
    leg("S9 --json：同一份判决的 JSON 形，有红退 1", rc == 1 and bool(doc.get("reds")) and isinstance(doc.get("fully_verified"), bool), f"rc={rc} {str(doc)[:200]}")
    rc, out = run("--selftest")
    leg("S9 自检口：活树有红退 1", rc == 1 and "pyfloor selftest: FAIL" in out, f"rc={rc} {out.strip()[-200:]}")
    put("sub/bad.py", None)
    put("tools/needs_pkg.py", "import zzz_no_such_pkg\n")
    rc, out = run()
    leg("S9 缺第三方包：不算过也不算红，归未验、退 0", rc == 0 and "pyfloor: 未验" in out and "tools/needs_pkg.py" in out, f"rc={rc} {out.strip()[-200:]}")
    put("tools/needs_pkg.py", None)
    put("tools/sub/x.py", "raise RuntimeError('子目录里的脚本不该被导入')\n")
    rc, out = run()
    leg("S9 执法口：tools/ 子目录里的脚本只过静态面", rc == 0 and "pyfloor: PASS" in out, f"rc={rc} {out.strip()[-200:]}")
    put("tools/floor-check.sh", 'set -u\nfails=0\n')
    rc, out = run()
    leg("S9 地板读不出退 2 且说的是判不出", rc == 2 and "判不出" in out and "地板单源读不出" in out, f"rc={rc} {out.strip()[-200:]}")
    put("tools/floor-check.sh", 'set -u\nFLOOR_PY="3.11"\nfails=0\n')
    rc, out = run("--bogus")
    leg("S9 用法错退 2", rc == 2 and "用法" in out, f"rc={rc} {out.strip()[-200:]}")
    rc, out = run("--json", "--bogus")
    leg("S9 --json 后面带别的也是用法错退 2", rc == 2, f"rc={rc}")
    # 低于地板的解释器：找得到一个就拿来跑副本——必须退 2、说的是低于地板；找不到就注明跳过
    old = None
    for cand in ("/usr/bin/python3", shutil.which("python3.9"), shutil.which("python3.10")):
        if cand and os.path.isfile(cand) and os.access(cand, os.X_OK):
            v = subprocess.run([cand, "-c", "import sys; print(sys.version_info[0], sys.version_info[1])"], capture_output=True, text=True)
            if v.returncode == 0 and tuple(int(x) for x in v.stdout.split()) < (3, 11):
                old = cand
                break
    if old is None:
        print("pyfloor 自检: 注——这台机器上找不到低于地板的解释器，「低于地板的解释器跑不了本件」一条跳过")
    else:
        rc, out = run("--selftest", interpreter=old)
        leg(f"S9 低于地板的解释器（{old}）跑不了本件：退 2、说的是低于地板", rc == 2 and "低于地板" in out, f"rc={rc} {out.strip()[-200:]}")


# ---------------------------------------------------------------- 主口
def main(argv: list[str]) -> int:
    try:
        return dispatch(argv)
    except FloorError as e:
        if argv == ["--json"]:
            print(json.dumps({"error": str(e)}, ensure_ascii=False))
        else:
            print(f"pyfloor: 判不出——{e}", file=sys.stderr)
        return 2


def dispatch(argv: list[str]) -> int:
    root = Path.cwd() if argv == ["--_probe"] else ROOT
    floor = read_floor(root)
    ensure_host_at_floor(sys.version_info, floor)
    if argv == ["--_probe"]:
        data = json.load(sys.stdin)
        print(json.dumps(probe(root, data["files"], data["tools"], tuple(data["floor"]) if data.get("floor") else floor,
                               frozenset(data.get("stdlib", ()))), ensure_ascii=False))
        return 0
    if argv == ["--selftest"]:
        base = Path(tempfile.mkdtemp(prefix="pyfloor-self-"))
        try:
            return selftest(ROOT, base)
        finally:
            shutil.rmtree(base, ignore_errors=True)
    if argv == ["--json"]:
        res = check(ROOT)
        print(json.dumps(res, ensure_ascii=False, indent=1))
        return 1 if res["reds"] else 0
    if argv:
        print(USAGE, file=sys.stderr)
        return 2
    res = check(ROOT)
    print_report(res)
    return 1 if res["reds"] else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
