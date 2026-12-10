// 把 ISO 3166-1 两字代码各自的地区名、首选小时制与中文名的拼音，从系统的 locale 数据里导出
// ——berry-locale 的数据源之一（tools/genlocale.py 读它烘表）。
//
// 用法：python3 tools/snap-tzdb.py 所定格的快照里取出 iso3166.tab 的代码列，喂给本脚本：
//     cut -f1 <zoneinfo>/iso3166.tab | grep -v '^#' | swift tools/dump-locale-names.swift > names.tsv
//
// 五列取自系统（Apple 的 CLDR 副本与系统的文字变换）：简体中文（zh_Hans_CN）下的地区名、英文
// （en_US）下的地区名、「只带地区的 locale」（und_<代码>）的首选小时制（h11 / h12 / h23 / h24）、
// 中文名的拼音（声调去掉、小写、音节之间留空格——中文的地区列表按它排：中国是「中国大陆」，
// 排在 zhong 下）。输出是制表符分隔的五列，表头四行 # 注释记着系统版本。只读系统的 locale 数据，
// 不联网、不读本机用户的任何设置。
//
// 生成物入库（user/berry-locale/names.tsv），平时不重跑；换系统版本重导时把表头的系统版本
// 一起换掉，再跑 tools/genlocale.py 重烘表。

import Foundation

let zh = Locale(identifier: "zh_Hans_CN")
let en = Locale(identifier: "en_US")
let version = ProcessInfo.processInfo.operatingSystemVersion
print("# names.tsv -- region names, preferred hour cycle and the pinyin of the zh-Hans name, per ISO 3166-1 alpha-2 code")
print("# source: this macOS's own locale data (Apple's copy of CLDR) and its text transforms, via Foundation")
print("# macOS \(version.majorVersion).\(version.minorVersion).\(version.patchVersion); columns: code, zh-Hans name, en name, hour cycle of und_<code>, pinyin of the zh-Hans name")
while let line = readLine() {
    let code = line.trimmingCharacters(in: .whitespaces)
    guard code.count == 2, code.allSatisfy({ $0.isASCII && $0.isUppercase }) else { continue }
    let zhName = zh.localizedString(forRegionCode: code) ?? ""
    let enName = en.localizedString(forRegionCode: code) ?? ""
    let cycle = Locale(identifier: "und_\(code)").hourCycle.rawValue
    let mutable = NSMutableString(string: zhName)
    CFStringTransform(mutable, nil, kCFStringTransformMandarinLatin, false)
    CFStringTransform(mutable, nil, kCFStringTransformStripDiacritics, false)
    // 拼音只留字母与空格：括号、连接号这类标点不参与排序（「科科斯（基林）群岛」的全角括号就去掉了）。
    let pinyin = (mutable as String).lowercased().filter { $0.isLetter || $0 == " " }.split(separator: " ").joined(separator: " ")
    print("\(code)\t\(zhName)\t\(enName)\t\(cycle)\t\(pinyin)")
}
