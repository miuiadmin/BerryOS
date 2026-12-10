//! 地区表与界面文案表——由 tools/genlocale.py 生成，不要手改。
//!
//! 数据源（都入库）：时区数据快照 `user/berry-tzdb/tzdata-2026f.tar`（ISO 3166-1 两字代码与
//! 国家到时区的对照）、`names.tsv`（简体中文与英文下的地区名、首选小时制）、`messages.tsv`
//! （界面文案）、生成器里手写的多时区国家的默认时区。漂移守卫：`python3 tools/genlocale.py
//! --check`（挂 just test-host）。
//!
//! 六张表：`STRS` 是全部 NUL 结尾的字符串；`ZONE_IDX` 是时区名在 `STRS` 里的偏移，按地区连成
//! 一片；`REGIONS` 按代码的字节序升序，一项对应一个地区；`MESSAGES` 按键的字节序升序，一项
//! 对应一条文案；`ORDER_EN` / `ORDER_ZH` 是两种语言下各一条地区显示序（`REGIONS` 的下标），
//! `INDEX_EN` / `INDEX_ZH` 是各自的字母索引。读法在 `lib.rs`。

use super::{MessageEntry, RegionEntry};

/// 地区的数目（ISO 3166-1 alpha-2 的全部代码）。
pub const REGION_COUNT: usize = 249;

/// 界面文案的条数。
pub const MESSAGE_COUNT: usize = 33;

/// 全部字符串，NUL 结尾，一个接一个；一个字符串一行，各行以反斜杠续行接成同一个字节串字面量
/// （Rust 既不拼接相邻字面量，concat! 也不收字节串）。
pub static STRS: &[u8] = b"Europe/Andorra\x00\
    \xe5\xae\x89\xe9\x81\x93\xe5\xb0\x94\x00\
    Andorra\x00\
    Asia/Dubai\x00\
    \xe9\x98\xbf\xe6\x8b\x89\xe4\xbc\xaf\xe8\x81\x94\xe5\x90\x88\xe9\x85\x8b\xe9\x95\xbf\xe5\x9b\xbd\x00\
    United Arab Emirates\x00\
    Asia/Kabul\x00\
    \xe9\x98\xbf\xe5\xaf\x8c\xe6\xb1\x97\x00\
    Afghanistan\x00\
    America/Antigua\x00\
    \xe5\xae\x89\xe6\x8f\x90\xe7\x93\x9c\xe5\x92\x8c\xe5\xb7\xb4\xe5\xb8\x83\xe8\xbe\xbe\x00\
    Antigua & Barbuda\x00\
    America/Anguilla\x00\
    \xe5\xae\x89\xe5\x9c\xad\xe6\x8b\x89\x00\
    Anguilla\x00\
    Europe/Tirane\x00\
    \xe9\x98\xbf\xe5\xb0\x94\xe5\xb7\xb4\xe5\xb0\xbc\xe4\xba\x9a\x00\
    Albania\x00\
    Asia/Yerevan\x00\
    \xe4\xba\x9a\xe7\xbe\x8e\xe5\xb0\xbc\xe4\xba\x9a\x00\
    Armenia\x00\
    Africa/Luanda\x00\
    \xe5\xae\x89\xe5\x93\xa5\xe6\x8b\x89\x00\
    Angola\x00\
    Antarctica/McMurdo\x00\
    Antarctica/Casey\x00\
    Antarctica/Davis\x00\
    Antarctica/DumontDUrville\x00\
    Antarctica/Mawson\x00\
    Antarctica/Palmer\x00\
    Antarctica/Rothera\x00\
    Antarctica/Syowa\x00\
    Antarctica/Troll\x00\
    Antarctica/Vostok\x00\
    \xe5\x8d\x97\xe6\x9e\x81\xe6\xb4\xb2\x00\
    Antarctica\x00\
    America/Argentina/Buenos_Aires\x00\
    America/Argentina/Cordoba\x00\
    America/Argentina/Salta\x00\
    America/Argentina/Jujuy\x00\
    America/Argentina/Tucuman\x00\
    America/Argentina/Catamarca\x00\
    America/Argentina/La_Rioja\x00\
    America/Argentina/San_Juan\x00\
    America/Argentina/Mendoza\x00\
    America/Argentina/San_Luis\x00\
    America/Argentina/Rio_Gallegos\x00\
    America/Argentina/Ushuaia\x00\
    \xe9\x98\xbf\xe6\xa0\xb9\xe5\xbb\xb7\x00\
    Argentina\x00\
    Pacific/Pago_Pago\x00\
    \xe7\xbe\x8e\xe5\xb1\x9e\xe8\x90\xa8\xe6\x91\xa9\xe4\xba\x9a\x00\
    American Samoa\x00\
    Europe/Vienna\x00\
    \xe5\xa5\xa5\xe5\x9c\xb0\xe5\x88\xa9\x00\
    Austria\x00\
    Australia/Lord_Howe\x00\
    Antarctica/Macquarie\x00\
    Australia/Hobart\x00\
    Australia/Melbourne\x00\
    Australia/Sydney\x00\
    Australia/Broken_Hill\x00\
    Australia/Brisbane\x00\
    Australia/Lindeman\x00\
    Australia/Adelaide\x00\
    Australia/Darwin\x00\
    Australia/Perth\x00\
    Australia/Eucla\x00\
    \xe6\xbe\xb3\xe5\xa4\xa7\xe5\x88\xa9\xe4\xba\x9a\x00\
    Australia\x00\
    America/Aruba\x00\
    \xe9\x98\xbf\xe9\xb2\x81\xe5\xb7\xb4\x00\
    Aruba\x00\
    Europe/Mariehamn\x00\
    \xe5\xa5\xa5\xe5\x85\xb0\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    \xc3\x85land Islands\x00\
    Asia/Baku\x00\
    \xe9\x98\xbf\xe5\xa1\x9e\xe6\x8b\x9c\xe7\x96\x86\x00\
    Azerbaijan\x00\
    Europe/Sarajevo\x00\
    \xe6\xb3\xa2\xe6\x96\xaf\xe5\xb0\xbc\xe4\xba\x9a\xe5\x92\x8c\xe9\xbb\x91\xe5\xa1\x9e\xe5\x93\xa5\xe7\xbb\xb4\xe9\x82\xa3\x00\
    Bosnia & Herzegovina\x00\
    America/Barbados\x00\
    \xe5\xb7\xb4\xe5\xb7\xb4\xe5\xa4\x9a\xe6\x96\xaf\x00\
    Barbados\x00\
    Asia/Dhaka\x00\
    \xe5\xad\x9f\xe5\x8a\xa0\xe6\x8b\x89\xe5\x9b\xbd\x00\
    Bangladesh\x00\
    Europe/Brussels\x00\
    \xe6\xaf\x94\xe5\x88\xa9\xe6\x97\xb6\x00\
    Belgium\x00\
    Africa/Ouagadougou\x00\
    \xe5\xb8\x83\xe5\x9f\xba\xe7\xba\xb3\xe6\xb3\x95\xe7\xb4\xa2\x00\
    Burkina Faso\x00\
    Europe/Sofia\x00\
    \xe4\xbf\x9d\xe5\x8a\xa0\xe5\x88\xa9\xe4\xba\x9a\x00\
    Bulgaria\x00\
    Asia/Bahrain\x00\
    \xe5\xb7\xb4\xe6\x9e\x97\x00\
    Bahrain\x00\
    Africa/Bujumbura\x00\
    \xe5\xb8\x83\xe9\x9a\x86\xe8\xbf\xaa\x00\
    Burundi\x00\
    Africa/Porto-Novo\x00\
    \xe8\xb4\x9d\xe5\xae\x81\x00\
    Benin\x00\
    America/St_Barthelemy\x00\
    \xe5\x9c\xa3\xe5\xb7\xb4\xe6\xb3\xb0\xe5\x8b\x92\xe7\xb1\xb3\x00\
    St. Barth\xc3\xa9lemy\x00\
    Atlantic/Bermuda\x00\
    \xe7\x99\xbe\xe6\x85\x95\xe5\xa4\xa7\x00\
    Bermuda\x00\
    Asia/Brunei\x00\
    \xe6\x96\x87\xe8\x8e\xb1\x00\
    Brunei\x00\
    America/La_Paz\x00\
    \xe7\x8e\xbb\xe5\x88\xa9\xe7\xbb\xb4\xe4\xba\x9a\x00\
    Bolivia\x00\
    America/Kralendijk\x00\
    \xe8\x8d\xb7\xe5\xb1\x9e\xe5\x8a\xa0\xe5\x8b\x92\xe6\xaf\x94\xe5\x8c\xba\x00\
    Caribbean Netherlands\x00\
    America/Noronha\x00\
    America/Belem\x00\
    America/Fortaleza\x00\
    America/Recife\x00\
    America/Araguaina\x00\
    America/Maceio\x00\
    America/Bahia\x00\
    America/Sao_Paulo\x00\
    America/Campo_Grande\x00\
    America/Cuiaba\x00\
    America/Santarem\x00\
    America/Porto_Velho\x00\
    America/Boa_Vista\x00\
    America/Manaus\x00\
    America/Eirunepe\x00\
    America/Rio_Branco\x00\
    \xe5\xb7\xb4\xe8\xa5\xbf\x00\
    Brazil\x00\
    America/Nassau\x00\
    \xe5\xb7\xb4\xe5\x93\x88\xe9\xa9\xac\x00\
    Bahamas\x00\
    Asia/Thimphu\x00\
    \xe4\xb8\x8d\xe4\xb8\xb9\x00\
    Bhutan\x00\
    UTC\x00\
    \xe5\xb8\x83\xe9\x9f\xa6\xe5\xb2\x9b\x00\
    Bouvet Island\x00\
    Africa/Gaborone\x00\
    \xe5\x8d\x9a\xe8\x8c\xa8\xe7\x93\xa6\xe7\xba\xb3\x00\
    Botswana\x00\
    Europe/Minsk\x00\
    \xe7\x99\xbd\xe4\xbf\x84\xe7\xbd\x97\xe6\x96\xaf\x00\
    Belarus\x00\
    America/Belize\x00\
    \xe4\xbc\xaf\xe5\x88\xa9\xe5\x85\xb9\x00\
    Belize\x00\
    America/St_Johns\x00\
    America/Halifax\x00\
    America/Glace_Bay\x00\
    America/Moncton\x00\
    America/Goose_Bay\x00\
    America/Blanc-Sablon\x00\
    America/Toronto\x00\
    America/Iqaluit\x00\
    America/Atikokan\x00\
    America/Winnipeg\x00\
    America/Resolute\x00\
    America/Rankin_Inlet\x00\
    America/Regina\x00\
    America/Swift_Current\x00\
    America/Edmonton\x00\
    America/Cambridge_Bay\x00\
    America/Inuvik\x00\
    America/Vancouver\x00\
    America/Creston\x00\
    America/Dawson_Creek\x00\
    America/Fort_Nelson\x00\
    America/Whitehorse\x00\
    America/Dawson\x00\
    \xe5\x8a\xa0\xe6\x8b\xbf\xe5\xa4\xa7\x00\
    Canada\x00\
    Indian/Cocos\x00\
    \xe7\xa7\x91\xe7\xa7\x91\xe6\x96\xaf\xef\xbc\x88\xe5\x9f\xba\xe6\x9e\x97\xef\xbc\x89\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Cocos (Keeling) Islands\x00\
    Africa/Kinshasa\x00\
    Africa/Lubumbashi\x00\
    \xe5\x88\x9a\xe6\x9e\x9c\xef\xbc\x88\xe9\x87\x91\xef\xbc\x89\x00\
    Congo - Kinshasa\x00\
    Africa/Bangui\x00\
    \xe4\xb8\xad\xe9\x9d\x9e\xe5\x85\xb1\xe5\x92\x8c\xe5\x9b\xbd\x00\
    Central African Republic\x00\
    Africa/Brazzaville\x00\
    \xe5\x88\x9a\xe6\x9e\x9c\xef\xbc\x88\xe5\xb8\x83\xef\xbc\x89\x00\
    Congo - Brazzaville\x00\
    Europe/Zurich\x00\
    \xe7\x91\x9e\xe5\xa3\xab\x00\
    Switzerland\x00\
    Africa/Abidjan\x00\
    \xe7\xa7\x91\xe7\x89\xb9\xe8\xbf\xaa\xe7\x93\xa6\x00\
    C\xc3\xb4te d\xe2\x80\x99Ivoire\x00\
    Pacific/Rarotonga\x00\
    \xe5\xba\x93\xe5\x85\x8b\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Cook Islands\x00\
    America/Santiago\x00\
    America/Coyhaique\x00\
    America/Punta_Arenas\x00\
    Pacific/Easter\x00\
    \xe6\x99\xba\xe5\x88\xa9\x00\
    Chile\x00\
    Africa/Douala\x00\
    \xe5\x96\x80\xe9\xba\xa6\xe9\x9a\x86\x00\
    Cameroon\x00\
    Asia/Shanghai\x00\
    Asia/Urumqi\x00\
    \xe4\xb8\xad\xe5\x9b\xbd\xe5\xa4\xa7\xe9\x99\x86\x00\
    China mainland\x00\
    America/Bogota\x00\
    \xe5\x93\xa5\xe4\xbc\xa6\xe6\xaf\x94\xe4\xba\x9a\x00\
    Colombia\x00\
    America/Costa_Rica\x00\
    \xe5\x93\xa5\xe6\x96\xaf\xe8\xbe\xbe\xe9\xbb\x8e\xe5\x8a\xa0\x00\
    Costa Rica\x00\
    America/Havana\x00\
    \xe5\x8f\xa4\xe5\xb7\xb4\x00\
    Cuba\x00\
    Atlantic/Cape_Verde\x00\
    \xe4\xbd\x9b\xe5\xbe\x97\xe8\xa7\x92\x00\
    Cape Verde\x00\
    America/Curacao\x00\
    \xe5\xba\x93\xe6\x8b\x89\xe7\xb4\xa2\x00\
    Cura\xc3\xa7ao\x00\
    Indian/Christmas\x00\
    \xe5\x9c\xa3\xe8\xaf\x9e\xe5\xb2\x9b\x00\
    Christmas Island\x00\
    Asia/Nicosia\x00\
    Asia/Famagusta\x00\
    \xe5\xa1\x9e\xe6\xb5\xa6\xe8\xb7\xaf\xe6\x96\xaf\x00\
    Cyprus\x00\
    Europe/Prague\x00\
    \xe6\x8d\xb7\xe5\x85\x8b\x00\
    Czechia\x00\
    Europe/Berlin\x00\
    Europe/Busingen\x00\
    \xe5\xbe\xb7\xe5\x9b\xbd\x00\
    Germany\x00\
    Africa/Djibouti\x00\
    \xe5\x90\x89\xe5\xb8\x83\xe6\x8f\x90\x00\
    Djibouti\x00\
    Europe/Copenhagen\x00\
    \xe4\xb8\xb9\xe9\xba\xa6\x00\
    Denmark\x00\
    America/Dominica\x00\
    \xe5\xa4\x9a\xe7\xb1\xb3\xe5\xb0\xbc\xe5\x85\x8b\x00\
    Dominica\x00\
    America/Santo_Domingo\x00\
    \xe5\xa4\x9a\xe7\xb1\xb3\xe5\xb0\xbc\xe5\x8a\xa0\xe5\x85\xb1\xe5\x92\x8c\xe5\x9b\xbd\x00\
    Dominican Republic\x00\
    Africa/Algiers\x00\
    \xe9\x98\xbf\xe5\xb0\x94\xe5\x8f\x8a\xe5\x88\xa9\xe4\xba\x9a\x00\
    Algeria\x00\
    America/Guayaquil\x00\
    Pacific/Galapagos\x00\
    \xe5\x8e\x84\xe7\x93\x9c\xe5\xa4\x9a\xe5\xb0\x94\x00\
    Ecuador\x00\
    Europe/Tallinn\x00\
    \xe7\x88\xb1\xe6\xb2\x99\xe5\xb0\xbc\xe4\xba\x9a\x00\
    Estonia\x00\
    Africa/Cairo\x00\
    \xe5\x9f\x83\xe5\x8f\x8a\x00\
    Egypt\x00\
    Africa/El_Aaiun\x00\
    \xe8\xa5\xbf\xe6\x92\x92\xe5\x93\x88\xe6\x8b\x89\x00\
    Western Sahara\x00\
    Africa/Asmara\x00\
    \xe5\x8e\x84\xe7\xab\x8b\xe7\x89\xb9\xe9\x87\x8c\xe4\xba\x9a\x00\
    Eritrea\x00\
    Europe/Madrid\x00\
    Africa/Ceuta\x00\
    Atlantic/Canary\x00\
    \xe8\xa5\xbf\xe7\x8f\xad\xe7\x89\x99\x00\
    Spain\x00\
    Africa/Addis_Ababa\x00\
    \xe5\x9f\x83\xe5\xa1\x9e\xe4\xbf\x84\xe6\xaf\x94\xe4\xba\x9a\x00\
    Ethiopia\x00\
    Europe/Helsinki\x00\
    \xe8\x8a\xac\xe5\x85\xb0\x00\
    Finland\x00\
    Pacific/Fiji\x00\
    \xe6\x96\x90\xe6\xb5\x8e\x00\
    Fiji\x00\
    Atlantic/Stanley\x00\
    \xe7\xa6\x8f\xe5\x85\x8b\xe5\x85\xb0\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Falkland Islands\x00\
    Pacific/Chuuk\x00\
    Pacific/Pohnpei\x00\
    Pacific/Kosrae\x00\
    \xe5\xaf\x86\xe5\x85\x8b\xe7\xbd\x97\xe5\xb0\xbc\xe8\xa5\xbf\xe4\xba\x9a\x00\
    Micronesia\x00\
    Atlantic/Faroe\x00\
    \xe6\xb3\x95\xe7\xbd\x97\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Faroe Islands\x00\
    Europe/Paris\x00\
    \xe6\xb3\x95\xe5\x9b\xbd\x00\
    France\x00\
    Africa/Libreville\x00\
    \xe5\x8a\xa0\xe8\x93\xac\x00\
    Gabon\x00\
    Europe/London\x00\
    \xe8\x8b\xb1\xe5\x9b\xbd\x00\
    United Kingdom\x00\
    America/Grenada\x00\
    \xe6\xa0\xbc\xe6\x9e\x97\xe7\xba\xb3\xe8\xbe\xbe\x00\
    Grenada\x00\
    Asia/Tbilisi\x00\
    \xe6\xa0\xbc\xe9\xb2\x81\xe5\x90\x89\xe4\xba\x9a\x00\
    Georgia\x00\
    America/Cayenne\x00\
    \xe6\xb3\x95\xe5\xb1\x9e\xe5\x9c\xad\xe4\xba\x9a\xe9\x82\xa3\x00\
    French Guiana\x00\
    Europe/Guernsey\x00\
    \xe6\xa0\xb9\xe8\xa5\xbf\xe5\xb2\x9b\x00\
    Guernsey\x00\
    Africa/Accra\x00\
    \xe5\x8a\xa0\xe7\xba\xb3\x00\
    Ghana\x00\
    Europe/Gibraltar\x00\
    \xe7\x9b\xb4\xe5\xb8\x83\xe7\xbd\x97\xe9\x99\x80\x00\
    Gibraltar\x00\
    America/Nuuk\x00\
    America/Danmarkshavn\x00\
    America/Scoresbysund\x00\
    America/Thule\x00\
    \xe6\xa0\xbc\xe9\x99\xb5\xe5\x85\xb0\x00\
    Greenland\x00\
    Africa/Banjul\x00\
    \xe5\x86\x88\xe6\xaf\x94\xe4\xba\x9a\x00\
    Gambia\x00\
    Africa/Conakry\x00\
    \xe5\x87\xa0\xe5\x86\x85\xe4\xba\x9a\x00\
    Guinea\x00\
    America/Guadeloupe\x00\
    \xe7\x93\x9c\xe5\xbe\xb7\xe7\xbd\x97\xe6\x99\xae\x00\
    Guadeloupe\x00\
    Africa/Malabo\x00\
    \xe8\xb5\xa4\xe9\x81\x93\xe5\x87\xa0\xe5\x86\x85\xe4\xba\x9a\x00\
    Equatorial Guinea\x00\
    Europe/Athens\x00\
    \xe5\xb8\x8c\xe8\x85\x8a\x00\
    Greece\x00\
    Atlantic/South_Georgia\x00\
    \xe5\x8d\x97\xe4\xb9\x94\xe6\xb2\xbb\xe4\xba\x9a\xe5\x92\x8c\xe5\x8d\x97\xe6\xa1\x91\xe5\xa8\x81\xe5\xa5\x87\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    So. Georgia & So. Sandwich Isl.\x00\
    America/Guatemala\x00\
    \xe5\x8d\xb1\xe5\x9c\xb0\xe9\xa9\xac\xe6\x8b\x89\x00\
    Guatemala\x00\
    Pacific/Guam\x00\
    \xe5\x85\xb3\xe5\xb2\x9b\x00\
    Guam\x00\
    Africa/Bissau\x00\
    \xe5\x87\xa0\xe5\x86\x85\xe4\xba\x9a\xe6\xaf\x94\xe7\xbb\x8d\x00\
    Guinea-Bissau\x00\
    America/Guyana\x00\
    \xe5\x9c\xad\xe4\xba\x9a\xe9\x82\xa3\x00\
    Guyana\x00\
    Asia/Hong_Kong\x00\
    \xe9\xa6\x99\xe6\xb8\xaf\x00\
    Hong Kong\x00\
    \xe8\xb5\xab\xe5\xbe\xb7\xe5\xb2\x9b\xe5\x92\x8c\xe9\xba\xa6\xe5\x85\x8b\xe5\x94\x90\xe7\xba\xb3\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Heard & McDonald Islands\x00\
    America/Tegucigalpa\x00\
    \xe6\xb4\xaa\xe9\x83\xbd\xe6\x8b\x89\xe6\x96\xaf\x00\
    Honduras\x00\
    Europe/Zagreb\x00\
    \xe5\x85\x8b\xe7\xbd\x97\xe5\x9c\xb0\xe4\xba\x9a\x00\
    Croatia\x00\
    America/Port-au-Prince\x00\
    \xe6\xb5\xb7\xe5\x9c\xb0\x00\
    Haiti\x00\
    Europe/Budapest\x00\
    \xe5\x8c\x88\xe7\x89\x99\xe5\x88\xa9\x00\
    Hungary\x00\
    Asia/Jakarta\x00\
    Asia/Pontianak\x00\
    Asia/Makassar\x00\
    Asia/Jayapura\x00\
    \xe5\x8d\xb0\xe5\xba\xa6\xe5\xb0\xbc\xe8\xa5\xbf\xe4\xba\x9a\x00\
    Indonesia\x00\
    Europe/Dublin\x00\
    \xe7\x88\xb1\xe5\xb0\x94\xe5\x85\xb0\x00\
    Ireland\x00\
    Asia/Jerusalem\x00\
    \xe4\xbb\xa5\xe8\x89\xb2\xe5\x88\x97\x00\
    Israel\x00\
    Europe/Isle_of_Man\x00\
    \xe9\xa9\xac\xe6\x81\xa9\xe5\xb2\x9b\x00\
    Isle of Man\x00\
    Asia/Kolkata\x00\
    \xe5\x8d\xb0\xe5\xba\xa6\x00\
    India\x00\
    Indian/Chagos\x00\
    \xe6\x9f\xa5\xe6\x88\x88\xe6\x96\xaf\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Chagos Archipelago\x00\
    Asia/Baghdad\x00\
    \xe4\xbc\x8a\xe6\x8b\x89\xe5\x85\x8b\x00\
    Iraq\x00\
    Asia/Tehran\x00\
    \xe4\xbc\x8a\xe6\x9c\x97\x00\
    Iran\x00\
    Atlantic/Reykjavik\x00\
    \xe5\x86\xb0\xe5\xb2\x9b\x00\
    Iceland\x00\
    Europe/Rome\x00\
    \xe6\x84\x8f\xe5\xa4\xa7\xe5\x88\xa9\x00\
    Italy\x00\
    Europe/Jersey\x00\
    \xe6\xb3\xbd\xe8\xa5\xbf\xe5\xb2\x9b\x00\
    Jersey\x00\
    America/Jamaica\x00\
    \xe7\x89\x99\xe4\xb9\xb0\xe5\x8a\xa0\x00\
    Jamaica\x00\
    Asia/Amman\x00\
    \xe7\xba\xa6\xe6\x97\xa6\x00\
    Jordan\x00\
    Asia/Tokyo\x00\
    \xe6\x97\xa5\xe6\x9c\xac\x00\
    Japan\x00\
    Africa/Nairobi\x00\
    \xe8\x82\xaf\xe5\xb0\xbc\xe4\xba\x9a\x00\
    Kenya\x00\
    Asia/Bishkek\x00\
    \xe5\x90\x89\xe5\xb0\x94\xe5\x90\x89\xe6\x96\xaf\xe6\x96\xaf\xe5\x9d\xa6\x00\
    Kyrgyzstan\x00\
    Asia/Phnom_Penh\x00\
    \xe6\x9f\xac\xe5\x9f\x94\xe5\xaf\xa8\x00\
    Cambodia\x00\
    Pacific/Tarawa\x00\
    Pacific/Kanton\x00\
    Pacific/Kiritimati\x00\
    \xe5\x9f\xba\xe9\x87\x8c\xe5\xb7\xb4\xe6\x96\xaf\x00\
    Kiribati\x00\
    Indian/Comoro\x00\
    \xe7\xa7\x91\xe6\x91\xa9\xe7\xbd\x97\x00\
    Comoros\x00\
    America/St_Kitts\x00\
    \xe5\x9c\xa3\xe5\x9f\xba\xe8\x8c\xa8\xe5\x92\x8c\xe5\xb0\xbc\xe7\xbb\xb4\xe6\x96\xaf\x00\
    St. Kitts & Nevis\x00\
    Asia/Pyongyang\x00\
    \xe6\x9c\x9d\xe9\xb2\x9c\x00\
    North Korea\x00\
    Asia/Seoul\x00\
    \xe9\x9f\xa9\xe5\x9b\xbd\x00\
    South Korea\x00\
    Asia/Kuwait\x00\
    \xe7\xa7\x91\xe5\xa8\x81\xe7\x89\xb9\x00\
    Kuwait\x00\
    America/Cayman\x00\
    \xe5\xbc\x80\xe6\x9b\xbc\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Cayman Islands\x00\
    Asia/Almaty\x00\
    Asia/Qyzylorda\x00\
    Asia/Qostanay\x00\
    Asia/Aqtobe\x00\
    Asia/Aqtau\x00\
    Asia/Atyrau\x00\
    Asia/Oral\x00\
    \xe5\x93\x88\xe8\x90\xa8\xe5\x85\x8b\xe6\x96\xaf\xe5\x9d\xa6\x00\
    Kazakhstan\x00\
    Asia/Vientiane\x00\
    \xe8\x80\x81\xe6\x8c\x9d\x00\
    Laos\x00\
    Asia/Beirut\x00\
    \xe9\xbb\x8e\xe5\xb7\xb4\xe5\xab\xa9\x00\
    Lebanon\x00\
    America/St_Lucia\x00\
    \xe5\x9c\xa3\xe5\x8d\xa2\xe8\xa5\xbf\xe4\xba\x9a\x00\
    St. Lucia\x00\
    Europe/Vaduz\x00\
    \xe5\x88\x97\xe6\x94\xaf\xe6\x95\xa6\xe5\xa3\xab\xe7\x99\xbb\x00\
    Liechtenstein\x00\
    Asia/Colombo\x00\
    \xe6\x96\xaf\xe9\x87\x8c\xe5\x85\xb0\xe5\x8d\xa1\x00\
    Sri Lanka\x00\
    Africa/Monrovia\x00\
    \xe5\x88\xa9\xe6\xaf\x94\xe9\x87\x8c\xe4\xba\x9a\x00\
    Liberia\x00\
    Africa/Maseru\x00\
    \xe8\x8e\xb1\xe7\xb4\xa2\xe6\x89\x98\x00\
    Lesotho\x00\
    Europe/Vilnius\x00\
    \xe7\xab\x8b\xe9\x99\xb6\xe5\xae\x9b\x00\
    Lithuania\x00\
    Europe/Luxembourg\x00\
    \xe5\x8d\xa2\xe6\xa3\xae\xe5\xa0\xa1\x00\
    Luxembourg\x00\
    Europe/Riga\x00\
    \xe6\x8b\x89\xe8\x84\xb1\xe7\xbb\xb4\xe4\xba\x9a\x00\
    Latvia\x00\
    Africa/Tripoli\x00\
    \xe5\x88\xa9\xe6\xaf\x94\xe4\xba\x9a\x00\
    Libya\x00\
    Africa/Casablanca\x00\
    \xe6\x91\xa9\xe6\xb4\x9b\xe5\x93\xa5\x00\
    Morocco\x00\
    Europe/Monaco\x00\
    \xe6\x91\xa9\xe7\xba\xb3\xe5\x93\xa5\x00\
    Monaco\x00\
    Europe/Chisinau\x00\
    \xe6\x91\xa9\xe5\xb0\x94\xe5\xa4\x9a\xe7\x93\xa6\x00\
    Moldova\x00\
    Europe/Podgorica\x00\
    \xe9\xbb\x91\xe5\xb1\xb1\x00\
    Montenegro\x00\
    America/Marigot\x00\
    \xe6\xb3\x95\xe5\xb1\x9e\xe5\x9c\xa3\xe9\xa9\xac\xe4\xb8\x81\x00\
    St. Martin\x00\
    Indian/Antananarivo\x00\
    \xe9\xa9\xac\xe8\xbe\xbe\xe5\x8a\xa0\xe6\x96\xaf\xe5\x8a\xa0\x00\
    Madagascar\x00\
    Pacific/Majuro\x00\
    Pacific/Kwajalein\x00\
    \xe9\xa9\xac\xe7\xbb\x8d\xe5\xb0\x94\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Marshall Islands\x00\
    Europe/Skopje\x00\
    \xe5\x8c\x97\xe9\xa9\xac\xe5\x85\xb6\xe9\xa1\xbf\x00\
    North Macedonia\x00\
    Africa/Bamako\x00\
    \xe9\xa9\xac\xe9\x87\x8c\x00\
    Mali\x00\
    Asia/Yangon\x00\
    \xe7\xbc\x85\xe7\x94\xb8\x00\
    Myanmar (Burma)\x00\
    Asia/Ulaanbaatar\x00\
    Asia/Hovd\x00\
    \xe8\x92\x99\xe5\x8f\xa4\x00\
    Mongolia\x00\
    Asia/Macau\x00\
    \xe6\xbe\xb3\xe9\x97\xa8\x00\
    Macao\x00\
    Pacific/Saipan\x00\
    \xe5\x8c\x97\xe9\xa9\xac\xe9\x87\x8c\xe4\xba\x9a\xe7\xba\xb3\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Northern Mariana Islands\x00\
    America/Martinique\x00\
    \xe9\xa9\xac\xe6\x8f\x90\xe5\xb0\xbc\xe5\x85\x8b\x00\
    Martinique\x00\
    Africa/Nouakchott\x00\
    \xe6\xaf\x9b\xe9\x87\x8c\xe5\xa1\x94\xe5\xb0\xbc\xe4\xba\x9a\x00\
    Mauritania\x00\
    America/Montserrat\x00\
    \xe8\x92\x99\xe7\x89\xb9\xe5\xa1\x9e\xe6\x8b\x89\xe7\x89\xb9\x00\
    Montserrat\x00\
    Europe/Malta\x00\
    \xe9\xa9\xac\xe8\x80\xb3\xe4\xbb\x96\x00\
    Malta\x00\
    Indian/Mauritius\x00\
    \xe6\xaf\x9b\xe9\x87\x8c\xe6\xb1\x82\xe6\x96\xaf\x00\
    Mauritius\x00\
    Indian/Maldives\x00\
    \xe9\xa9\xac\xe5\xb0\x94\xe4\xbb\xa3\xe5\xa4\xab\x00\
    Maldives\x00\
    Africa/Blantyre\x00\
    \xe9\xa9\xac\xe6\x8b\x89\xe7\xbb\xb4\x00\
    Malawi\x00\
    America/Mexico_City\x00\
    America/Cancun\x00\
    America/Merida\x00\
    America/Monterrey\x00\
    America/Matamoros\x00\
    America/Chihuahua\x00\
    America/Ciudad_Juarez\x00\
    America/Ojinaga\x00\
    America/Mazatlan\x00\
    America/Bahia_Banderas\x00\
    America/Hermosillo\x00\
    America/Tijuana\x00\
    \xe5\xa2\xa8\xe8\xa5\xbf\xe5\x93\xa5\x00\
    Mexico\x00\
    Asia/Kuala_Lumpur\x00\
    Asia/Kuching\x00\
    \xe9\xa9\xac\xe6\x9d\xa5\xe8\xa5\xbf\xe4\xba\x9a\x00\
    Malaysia\x00\
    Africa/Maputo\x00\
    \xe8\x8e\xab\xe6\xa1\x91\xe6\xaf\x94\xe5\x85\x8b\x00\
    Mozambique\x00\
    Africa/Windhoek\x00\
    \xe7\xba\xb3\xe7\xb1\xb3\xe6\xaf\x94\xe4\xba\x9a\x00\
    Namibia\x00\
    Pacific/Noumea\x00\
    \xe6\x96\xb0\xe5\x96\x80\xe9\x87\x8c\xe5\xa4\x9a\xe5\xb0\xbc\xe4\xba\x9a\x00\
    New Caledonia\x00\
    Africa/Niamey\x00\
    \xe5\xb0\xbc\xe6\x97\xa5\xe5\xb0\x94\x00\
    Niger\x00\
    Pacific/Norfolk\x00\
    \xe8\xaf\xba\xe7\xa6\x8f\xe5\x85\x8b\xe5\xb2\x9b\x00\
    Norfolk Island\x00\
    Africa/Lagos\x00\
    \xe5\xb0\xbc\xe6\x97\xa5\xe5\x88\xa9\xe4\xba\x9a\x00\
    Nigeria\x00\
    America/Managua\x00\
    \xe5\xb0\xbc\xe5\x8a\xa0\xe6\x8b\x89\xe7\x93\x9c\x00\
    Nicaragua\x00\
    Europe/Amsterdam\x00\
    \xe8\x8d\xb7\xe5\x85\xb0\x00\
    Netherlands\x00\
    Europe/Oslo\x00\
    \xe6\x8c\xaa\xe5\xa8\x81\x00\
    Norway\x00\
    Asia/Kathmandu\x00\
    \xe5\xb0\xbc\xe6\xb3\x8a\xe5\xb0\x94\x00\
    Nepal\x00\
    Pacific/Nauru\x00\
    \xe7\x91\x99\xe9\xb2\x81\x00\
    Nauru\x00\
    Pacific/Niue\x00\
    \xe7\xba\xbd\xe5\x9f\x83\x00\
    Niue\x00\
    Pacific/Auckland\x00\
    Pacific/Chatham\x00\
    \xe6\x96\xb0\xe8\xa5\xbf\xe5\x85\xb0\x00\
    New Zealand\x00\
    Asia/Muscat\x00\
    \xe9\x98\xbf\xe6\x9b\xbc\x00\
    Oman\x00\
    America/Panama\x00\
    \xe5\xb7\xb4\xe6\x8b\xbf\xe9\xa9\xac\x00\
    Panama\x00\
    America/Lima\x00\
    \xe7\xa7\x98\xe9\xb2\x81\x00\
    Peru\x00\
    Pacific/Tahiti\x00\
    Pacific/Marquesas\x00\
    Pacific/Gambier\x00\
    \xe6\xb3\x95\xe5\xb1\x9e\xe6\xb3\xa2\xe5\x88\xa9\xe5\xb0\xbc\xe8\xa5\xbf\xe4\xba\x9a\x00\
    French Polynesia\x00\
    Pacific/Port_Moresby\x00\
    Pacific/Bougainville\x00\
    \xe5\xb7\xb4\xe5\xb8\x83\xe4\xba\x9a\xe6\x96\xb0\xe5\x87\xa0\xe5\x86\x85\xe4\xba\x9a\x00\
    Papua New Guinea\x00\
    Asia/Manila\x00\
    \xe8\x8f\xb2\xe5\xbe\x8b\xe5\xae\xbe\x00\
    Philippines\x00\
    Asia/Karachi\x00\
    \xe5\xb7\xb4\xe5\x9f\xba\xe6\x96\xaf\xe5\x9d\xa6\x00\
    Pakistan\x00\
    Europe/Warsaw\x00\
    \xe6\xb3\xa2\xe5\x85\xb0\x00\
    Poland\x00\
    America/Miquelon\x00\
    \xe5\x9c\xa3\xe7\x9a\xae\xe5\x9f\x83\xe5\xb0\x94\xe5\x92\x8c\xe5\xaf\x86\xe5\x85\x8b\xe9\x9a\x86\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    St. Pierre & Miquelon\x00\
    Pacific/Pitcairn\x00\
    \xe7\x9a\xae\xe7\x89\xb9\xe5\x87\xaf\xe6\x81\xa9\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Pitcairn Islands\x00\
    America/Puerto_Rico\x00\
    \xe6\xb3\xa2\xe5\xa4\x9a\xe9\xbb\x8e\xe5\x90\x84\x00\
    Puerto Rico\x00\
    Asia/Gaza\x00\
    Asia/Hebron\x00\
    \xe5\xb7\xb4\xe5\x8b\x92\xe6\x96\xaf\xe5\x9d\xa6\xe9\xa2\x86\xe5\x9c\x9f\x00\
    Palestinian Territories\x00\
    Europe/Lisbon\x00\
    Atlantic/Madeira\x00\
    Atlantic/Azores\x00\
    \xe8\x91\xa1\xe8\x90\x84\xe7\x89\x99\x00\
    Portugal\x00\
    Pacific/Palau\x00\
    \xe5\xb8\x95\xe5\x8a\xb3\x00\
    Palau\x00\
    America/Asuncion\x00\
    \xe5\xb7\xb4\xe6\x8b\x89\xe5\x9c\xad\x00\
    Paraguay\x00\
    Asia/Qatar\x00\
    \xe5\x8d\xa1\xe5\xa1\x94\xe5\xb0\x94\x00\
    Qatar\x00\
    Indian/Reunion\x00\
    \xe7\x95\x99\xe5\xb0\xbc\xe6\xb1\xaa\x00\
    R\xc3\xa9union\x00\
    Europe/Bucharest\x00\
    \xe7\xbd\x97\xe9\xa9\xac\xe5\xb0\xbc\xe4\xba\x9a\x00\
    Romania\x00\
    Europe/Belgrade\x00\
    \xe5\xa1\x9e\xe5\xb0\x94\xe7\xbb\xb4\xe4\xba\x9a\x00\
    Serbia\x00\
    Europe/Kaliningrad\x00\
    Europe/Moscow\x00\
    Europe/Kirov\x00\
    Europe/Volgograd\x00\
    Europe/Astrakhan\x00\
    Europe/Saratov\x00\
    Europe/Ulyanovsk\x00\
    Europe/Samara\x00\
    Asia/Yekaterinburg\x00\
    Asia/Omsk\x00\
    Asia/Novosibirsk\x00\
    Asia/Barnaul\x00\
    Asia/Tomsk\x00\
    Asia/Novokuznetsk\x00\
    Asia/Krasnoyarsk\x00\
    Asia/Irkutsk\x00\
    Asia/Chita\x00\
    Asia/Yakutsk\x00\
    Asia/Khandyga\x00\
    Asia/Vladivostok\x00\
    Asia/Ust-Nera\x00\
    Asia/Magadan\x00\
    Asia/Sakhalin\x00\
    Asia/Srednekolymsk\x00\
    Asia/Kamchatka\x00\
    Asia/Anadyr\x00\
    \xe4\xbf\x84\xe7\xbd\x97\xe6\x96\xaf\x00\
    Russia\x00\
    Africa/Kigali\x00\
    \xe5\x8d\xa2\xe6\x97\xba\xe8\xbe\xbe\x00\
    Rwanda\x00\
    Asia/Riyadh\x00\
    \xe6\xb2\x99\xe7\x89\xb9\xe9\x98\xbf\xe6\x8b\x89\xe4\xbc\xaf\x00\
    Saudi Arabia\x00\
    Pacific/Guadalcanal\x00\
    \xe6\x89\x80\xe7\xbd\x97\xe9\x97\xa8\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Solomon Islands\x00\
    Indian/Mahe\x00\
    \xe5\xa1\x9e\xe8\x88\x8c\xe5\xb0\x94\x00\
    Seychelles\x00\
    Africa/Khartoum\x00\
    \xe8\x8b\x8f\xe4\xb8\xb9\x00\
    Sudan\x00\
    Europe/Stockholm\x00\
    \xe7\x91\x9e\xe5\x85\xb8\x00\
    Sweden\x00\
    Asia/Singapore\x00\
    \xe6\x96\xb0\xe5\x8a\xa0\xe5\x9d\xa1\x00\
    Singapore\x00\
    Atlantic/St_Helena\x00\
    \xe5\x9c\xa3\xe8\xb5\xab\xe5\x8b\x92\xe6\x8b\xbf\x00\
    St. Helena\x00\
    Europe/Ljubljana\x00\
    \xe6\x96\xaf\xe6\xb4\x9b\xe6\x96\x87\xe5\xb0\xbc\xe4\xba\x9a\x00\
    Slovenia\x00\
    Arctic/Longyearbyen\x00\
    \xe6\x96\xaf\xe7\x93\xa6\xe5\xb0\x94\xe5\xb7\xb4\xe5\x92\x8c\xe6\x89\xac\xe9\xa9\xac\xe5\xbb\xb6\x00\
    Svalbard & Jan Mayen\x00\
    Europe/Bratislava\x00\
    \xe6\x96\xaf\xe6\xb4\x9b\xe4\xbc\x90\xe5\x85\x8b\x00\
    Slovakia\x00\
    Africa/Freetown\x00\
    \xe5\xa1\x9e\xe6\x8b\x89\xe5\x88\xa9\xe6\x98\x82\x00\
    Sierra Leone\x00\
    Europe/San_Marino\x00\
    \xe5\x9c\xa3\xe9\xa9\xac\xe5\x8a\x9b\xe8\xaf\xba\x00\
    San Marino\x00\
    Africa/Dakar\x00\
    \xe5\xa1\x9e\xe5\x86\x85\xe5\x8a\xa0\xe5\xb0\x94\x00\
    Senegal\x00\
    Africa/Mogadishu\x00\
    \xe7\xb4\xa2\xe9\xa9\xac\xe9\x87\x8c\x00\
    Somalia\x00\
    America/Paramaribo\x00\
    \xe8\x8b\x8f\xe9\x87\x8c\xe5\x8d\x97\x00\
    Suriname\x00\
    Africa/Juba\x00\
    \xe5\x8d\x97\xe8\x8b\x8f\xe4\xb8\xb9\x00\
    South Sudan\x00\
    Africa/Sao_Tome\x00\
    \xe5\x9c\xa3\xe5\xa4\x9a\xe7\xbe\x8e\xe5\x92\x8c\xe6\x99\xae\xe6\x9e\x97\xe8\xa5\xbf\xe6\xaf\x94\x00\
    S\xc3\xa3o Tom\xc3\xa9 & Pr\xc3\xadncipe\x00\
    America/El_Salvador\x00\
    \xe8\x90\xa8\xe5\xb0\x94\xe7\x93\xa6\xe5\xa4\x9a\x00\
    El Salvador\x00\
    America/Lower_Princes\x00\
    \xe8\x8d\xb7\xe5\xb1\x9e\xe5\x9c\xa3\xe9\xa9\xac\xe4\xb8\x81\x00\
    Sint Maarten\x00\
    Asia/Damascus\x00\
    \xe5\x8f\x99\xe5\x88\xa9\xe4\xba\x9a\x00\
    Syria\x00\
    Africa/Mbabane\x00\
    \xe6\x96\xaf\xe5\xa8\x81\xe5\xa3\xab\xe5\x85\xb0\x00\
    Eswatini\x00\
    America/Grand_Turk\x00\
    \xe7\x89\xb9\xe5\x85\x8b\xe6\x96\xaf\xe5\x92\x8c\xe5\x87\xaf\xe7\xa7\x91\xe6\x96\xaf\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    Turks & Caicos Islands\x00\
    Africa/Ndjamena\x00\
    \xe4\xb9\x8d\xe5\xbe\x97\x00\
    Chad\x00\
    Indian/Kerguelen\x00\
    \xe6\xb3\x95\xe5\xb1\x9e\xe5\x8d\x97\xe9\x83\xa8\xe9\xa2\x86\xe5\x9c\xb0\x00\
    French Southern Territories\x00\
    Africa/Lome\x00\
    \xe5\xa4\x9a\xe5\x93\xa5\x00\
    Togo\x00\
    Asia/Bangkok\x00\
    \xe6\xb3\xb0\xe5\x9b\xbd\x00\
    Thailand\x00\
    Asia/Dushanbe\x00\
    \xe5\xa1\x94\xe5\x90\x89\xe5\x85\x8b\xe6\x96\xaf\xe5\x9d\xa6\x00\
    Tajikistan\x00\
    Pacific/Fakaofo\x00\
    \xe6\x89\x98\xe5\x85\x8b\xe5\x8a\xb3\x00\
    Tokelau\x00\
    Asia/Dili\x00\
    \xe4\xb8\x9c\xe5\xb8\x9d\xe6\xb1\xb6\x00\
    Timor-Leste\x00\
    Asia/Ashgabat\x00\
    \xe5\x9c\x9f\xe5\xba\x93\xe6\x9b\xbc\xe6\x96\xaf\xe5\x9d\xa6\x00\
    Turkmenistan\x00\
    Africa/Tunis\x00\
    \xe7\xaa\x81\xe5\xb0\xbc\xe6\x96\xaf\x00\
    Tunisia\x00\
    Pacific/Tongatapu\x00\
    \xe6\xb1\xa4\xe5\x8a\xa0\x00\
    Tonga\x00\
    Europe/Istanbul\x00\
    \xe5\x9c\x9f\xe8\x80\xb3\xe5\x85\xb6\x00\
    T\xc3\xbcrkiye\x00\
    America/Port_of_Spain\x00\
    \xe7\x89\xb9\xe7\xab\x8b\xe5\xb0\xbc\xe8\xbe\xbe\xe5\x92\x8c\xe5\xa4\x9a\xe5\xb7\xb4\xe5\x93\xa5\x00\
    Trinidad & Tobago\x00\
    Pacific/Funafuti\x00\
    \xe5\x9b\xbe\xe7\x93\xa6\xe5\x8d\xa2\x00\
    Tuvalu\x00\
    Asia/Taipei\x00\
    \xe5\x8f\xb0\xe6\xb9\xbe\x00\
    Taiwan\x00\
    Africa/Dar_es_Salaam\x00\
    \xe5\x9d\xa6\xe6\xa1\x91\xe5\xb0\xbc\xe4\xba\x9a\x00\
    Tanzania\x00\
    Europe/Simferopol\x00\
    Europe/Kyiv\x00\
    \xe4\xb9\x8c\xe5\x85\x8b\xe5\x85\xb0\x00\
    Ukraine\x00\
    Africa/Kampala\x00\
    \xe4\xb9\x8c\xe5\xb9\xb2\xe8\xbe\xbe\x00\
    Uganda\x00\
    Pacific/Midway\x00\
    Pacific/Wake\x00\
    \xe7\xbe\x8e\xe5\x9b\xbd\xe6\x9c\xac\xe5\x9c\x9f\xe5\xa4\x96\xe5\xb0\x8f\xe5\xb2\x9b\xe5\xb1\xbf\x00\
    U.S. Outlying Islands\x00\
    America/New_York\x00\
    America/Detroit\x00\
    America/Kentucky/Louisville\x00\
    America/Kentucky/Monticello\x00\
    America/Indiana/Indianapolis\x00\
    America/Indiana/Vincennes\x00\
    America/Indiana/Winamac\x00\
    America/Indiana/Marengo\x00\
    America/Indiana/Petersburg\x00\
    America/Indiana/Vevay\x00\
    America/Chicago\x00\
    America/Indiana/Tell_City\x00\
    America/Indiana/Knox\x00\
    America/Menominee\x00\
    America/North_Dakota/Center\x00\
    America/North_Dakota/New_Salem\x00\
    America/North_Dakota/Beulah\x00\
    America/Denver\x00\
    America/Boise\x00\
    America/Phoenix\x00\
    America/Los_Angeles\x00\
    America/Anchorage\x00\
    America/Juneau\x00\
    America/Sitka\x00\
    America/Metlakatla\x00\
    America/Yakutat\x00\
    America/Nome\x00\
    America/Adak\x00\
    Pacific/Honolulu\x00\
    \xe7\xbe\x8e\xe5\x9b\xbd\x00\
    United States\x00\
    America/Montevideo\x00\
    \xe4\xb9\x8c\xe6\x8b\x89\xe5\x9c\xad\x00\
    Uruguay\x00\
    Asia/Samarkand\x00\
    Asia/Tashkent\x00\
    \xe4\xb9\x8c\xe5\x85\xb9\xe5\x88\xab\xe5\x85\x8b\xe6\x96\xaf\xe5\x9d\xa6\x00\
    Uzbekistan\x00\
    Europe/Vatican\x00\
    \xe6\xa2\xb5\xe8\x92\x82\xe5\x86\x88\x00\
    Vatican City\x00\
    America/St_Vincent\x00\
    \xe5\x9c\xa3\xe6\x96\x87\xe6\xa3\xae\xe7\x89\xb9\xe5\x92\x8c\xe6\xa0\xbc\xe6\x9e\x97\xe7\xba\xb3\xe4\xb8\x81\xe6\x96\xaf\x00\
    St. Vincent & Grenadines\x00\
    America/Caracas\x00\
    \xe5\xa7\x94\xe5\x86\x85\xe7\x91\x9e\xe6\x8b\x89\x00\
    Venezuela\x00\
    America/Tortola\x00\
    \xe8\x8b\xb1\xe5\xb1\x9e\xe7\xbb\xb4\xe5\xb0\x94\xe4\xba\xac\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    British Virgin Islands\x00\
    America/St_Thomas\x00\
    \xe7\xbe\x8e\xe5\xb1\x9e\xe7\xbb\xb4\xe5\xb0\x94\xe4\xba\xac\xe7\xbe\xa4\xe5\xb2\x9b\x00\
    U.S. Virgin Islands\x00\
    Asia/Ho_Chi_Minh\x00\
    \xe8\xb6\x8a\xe5\x8d\x97\x00\
    Vietnam\x00\
    Pacific/Efate\x00\
    \xe7\x93\xa6\xe5\x8a\xaa\xe9\x98\xbf\xe5\x9b\xbe\x00\
    Vanuatu\x00\
    Pacific/Wallis\x00\
    \xe7\x93\xa6\xe5\x88\xa9\xe6\x96\xaf\xe5\x92\x8c\xe5\xaf\x8c\xe5\x9b\xbe\xe7\xba\xb3\x00\
    Wallis & Futuna\x00\
    Pacific/Apia\x00\
    \xe8\x90\xa8\xe6\x91\xa9\xe4\xba\x9a\x00\
    Samoa\x00\
    Asia/Aden\x00\
    \xe4\xb9\x9f\xe9\x97\xa8\x00\
    Yemen\x00\
    Indian/Mayotte\x00\
    \xe9\xa9\xac\xe7\xba\xa6\xe7\x89\xb9\x00\
    Mayotte\x00\
    Africa/Johannesburg\x00\
    \xe5\x8d\x97\xe9\x9d\x9e\x00\
    South Africa\x00\
    Africa/Lusaka\x00\
    \xe8\xb5\x9e\xe6\xaf\x94\xe4\xba\x9a\x00\
    Zambia\x00\
    Africa/Harare\x00\
    \xe6\xb4\xa5\xe5\xb7\xb4\xe5\xb8\x83\xe9\x9f\xa6\x00\
    Zimbabwe\x00\
    app.browser\x00\
    \xe6\xb5\x8f\xe8\xa7\x88\xe5\x99\xa8\x00\
    Browser\x00\
    app.camera\x00\
    \xe7\x9b\xb8\xe6\x9c\xba\x00\
    Camera\x00\
    app.contacts\x00\
    \xe8\x81\x94\xe7\xb3\xbb\xe4\xba\xba\x00\
    Contacts\x00\
    app.files\x00\
    \xe6\x96\x87\xe4\xbb\xb6\x00\
    Files\x00\
    app.mms\x00\
    \xe4\xbf\xa1\xe6\x81\xaf\x00\
    Messages\x00\
    app.photos\x00\
    \xe7\x85\xa7\xe7\x89\x87\x00\
    Photos\x00\
    app.settings\x00\
    \xe8\xae\xbe\xe7\xbd\xae\x00\
    Settings\x00\
    app.terminal\x00\
    \xe7\xbb\x88\xe7\xab\xaf\x00\
    Terminal\x00\
    lang.self.en\x00\
    English\x00\
    lang.self.zh\x00\
    \xe7\xae\x80\xe4\xbd\x93\xe4\xb8\xad\xe6\x96\x87\x00\
    meridiem.am\x00\
    \xe4\xb8\x8a\xe5\x8d\x88\x00\
    AM\x00\
    meridiem.pm\x00\
    \xe4\xb8\x8b\xe5\x8d\x88\x00\
    PM\x00\
    settings.auto_sync\x00\
    \xe8\x87\xaa\xe5\x8a\xa8\xe5\x90\x8c\xe6\xad\xa5\x00\
    Auto-sync\x00\
    settings.bluetooth\x00\
    \xe8\x93\x9d\xe7\x89\x99\x00\
    Bluetooth\x00\
    settings.brightness\x00\
    \xe4\xba\xae\xe5\xba\xa6\x00\
    Brightness\x00\
    settings.corner_radius\x00\
    \xe5\x9c\x86\xe8\xa7\x92\x00\
    Corner radius\x00\
    settings.dark_theme\x00\
    \xe6\xb7\xb1\xe8\x89\xb2\xe6\xa8\xa1\xe5\xbc\x8f\x00\
    Dark theme\x00\
    settings.display\x00\
    \xe6\x98\xbe\xe7\xa4\xba\x00\
    Display\x00\
    settings.display_scale\x00\
    \xe6\x98\xbe\xe7\xa4\xba\xe5\xa4\xa7\xe5\xb0\x8f\x00\
    Display size\x00\
    settings.font_scale\x00\
    \xe5\xad\x97\xe4\xbd\x93\xe5\xa4\xa7\xe5\xb0\x8f\x00\
    Font size\x00\
    settings.lang_time\x00\
    \xe8\xaf\xad\xe8\xa8\x80\xe4\xb8\x8e\xe6\x97\xb6\xe9\x97\xb4\x00\
    Language & time\x00\
    settings.language\x00\
    \xe8\xaf\xad\xe8\xa8\x80\x00\
    Language\x00\
    settings.recents\x00\
    \xe5\xa4\x9a\xe4\xbb\xbb\xe5\x8a\xa1\xe5\x8d\xa1\xe7\x89\x87\x00\
    Recent apps\x00\
    settings.recents.floating\x00\
    \xe6\x82\xac\xe6\xb5\xae\xe5\x8d\xa1\xe7\x89\x87\x00\
    Floating\x00\
    settings.recents.stacked\x00\
    \xe5\x8d\xa1\xe7\x89\x87\xe5\xa0\x86\xe5\x8f\xa0\x00\
    Stacked\x00\
    settings.region\x00\
    \xe5\x9c\xb0\xe5\x8c\xba\x00\
    Region\x00\
    settings.time_format\x00\
    \xe6\x97\xb6\xe9\x97\xb4\xe6\xa0\xbc\xe5\xbc\x8f\x00\
    Time format\x00\
    settings.time_format.12\x00\
    12 \xe5\xb0\x8f\xe6\x97\xb6\xe5\x88\xb6\x00\
    12-hour\x00\
    settings.time_format.24\x00\
    24 \xe5\xb0\x8f\xe6\x97\xb6\xe5\x88\xb6\x00\
    24-hour\x00\
    settings.time_format.auto\x00\
    \xe8\x87\xaa\xe5\x8a\xa8\x00\
    Auto\x00\
    settings.time_zone\x00\
    \xe6\x97\xb6\xe5\x8c\xba\x00\
    Time zone\x00\
    settings.title\x00\
    settings.wifi\x00\
    Wi-Fi\x00";

/// 时区名在 `STRS` 里的偏移；第 i 个地区的时区是 `ZONE_IDX[zones..zones + zones_len]`。
pub static ZONE_IDX: [u16; 420] = [
    0, 33, 90, 123, 179, 215, 253, 287, 318, 337, 354, 371,
    397, 415, 433, 452, 469, 486, 525, 556, 582, 606, 630, 656,
    684, 711, 738, 764, 791, 822, 868, 917, 949, 969, 990, 1007,
    1027, 1044, 1066, 1085, 1104, 1123, 1140, 1156, 1195, 1225, 1270, 1304,
    1372, 1411, 1446, 1480, 1528, 1563, 1591, 1626, 1657, 1711, 1746, 1772,
    1808, 1868, 1884, 1898, 1916, 1931, 1949, 1964, 1978, 1996, 2017, 2032,
    2049, 2069, 2087, 2102, 2119, 2152, 2185, 2212, 2240, 2278, 2312, 2344,
    2361, 2377, 2395, 2411, 2429, 2450, 2466, 2482, 2499, 2516, 2533, 2554,
    2569, 2591, 2608, 2630, 2645, 2663, 2679, 2700, 2720, 2739, 2771, 2836,
    2852, 2903, 2958, 3013, 3046, 3091, 3135, 3152, 3170, 3191, 3219, 3252,
    3266, 3306, 3343, 3389, 3416, 3457, 3492, 3536, 3549, 3584, 3613, 3627,
    3658, 3693, 3726, 3765, 3828, 3867, 3885, 3924, 3960, 3986, 4030, 4068,
    4082, 4095, 4127, 4171, 4202, 4227, 4277, 4291, 4307, 4352, 4394, 4421,
    4452, 4488, 4525, 4559, 4605, 4640, 4666, 4706, 4719, 4740, 4761, 4795,
    4826, 4858, 4901, 4949, 4977, 5066, 5107, 5132, 5176, 5208, 2212, 5296,
    5338, 5373, 5409, 5443, 5456, 5471, 5485, 5525, 5557, 5589, 5630, 5656,
    5705, 5733, 5757, 5791, 5819, 5850, 5884, 5909, 5933, 5964, 6007, 6042,
    6057, 6072, 6113, 6145, 6202, 6236, 6266, 6295, 6338, 6350, 6365, 6379,
    6391, 6402, 6414, 6451, 6478, 6508, 6548, 6591, 6627, 6664, 6696, 6731,
    6770, 6802, 6833, 6869, 6900, 6937, 6972, 7015, 7062, 7077, 7128, 7171,
    7197, 7232, 7249, 7275, 7299, 7361, 7404, 7449, 7495, 7524, 7564, 7602,
    7635, 7655, 7670, 7685, 7703, 7721, 7739, 7761, 7777, 7794, 7817, 7836,
    7869, 7887, 7922, 7960, 7997, 8045, 8075, 8119, 8153, 8192, 8228, 8254,
    8285, 8312, 8337, 8354, 8392, 8416, 8448, 8473, 8488, 8506, 8561, 8582,
    8642, 8676, 8711, 8739, 8809, 8862, 8907, 8917, 8972, 8986, 9003, 9038,
    9065, 9101, 9128, 9162, 9200, 9236, 9255, 9269, 9282, 9299, 9316, 9331,
    9348, 9362, 9381, 9391, 9408, 9421, 9432, 9450, 9467, 9480, 9491, 9504,
    9518, 9535, 9549, 9562, 9576, 9595, 9610, 9639, 9670, 9711, 9763, 9796,
    9825, 9856, 9891, 9934, 9976, 10042, 10082, 10124, 10166, 10200, 10235, 10273,
    10307, 10371, 10416, 10467, 10497, 10534, 10604, 10632, 10696, 10720, 10749, 10790,
    10824, 10856, 10899, 10930, 10961, 10996, 11061, 11095, 11121, 11164, 11182, 11212,
    11244, 11259, 11319, 11336, 11352, 11380, 11408, 11437, 11463, 11487, 11511, 11538,
    11560, 11576, 11602, 11623, 11641, 11669, 11700, 11728, 11743, 11757, 11773, 11793,
    11811, 11826, 11840, 11859, 11875, 11888, 11901, 11939, 11976, 11991, 12035, 12073,
    12148, 12187, 12248, 12308, 12340, 12375, 12428, 12457, 12480, 12513, 12553, 12584,
];

/// 地区目录，按代码的字节序严格升序。
pub static REGIONS: [RegionEntry; REGION_COUNT] = [
    RegionEntry { code: *b"AD", flags: 0, zones: 0, zones_len: 1, default_zone: 0, zh: 15, en: 25 },
    RegionEntry { code: *b"AE", flags: 1, zones: 1, zones_len: 1, default_zone: 0, zh: 44, en: 69 },
    RegionEntry { code: *b"AF", flags: 0, zones: 2, zones_len: 1, default_zone: 0, zh: 101, en: 111 },
    RegionEntry { code: *b"AG", flags: 1, zones: 3, zones_len: 1, default_zone: 0, zh: 139, en: 161 },
    RegionEntry { code: *b"AI", flags: 0, zones: 4, zones_len: 1, default_zone: 0, zh: 196, en: 206 },
    RegionEntry { code: *b"AL", flags: 1, zones: 5, zones_len: 1, default_zone: 0, zh: 229, en: 245 },
    RegionEntry { code: *b"AM", flags: 0, zones: 6, zones_len: 1, default_zone: 0, zh: 266, en: 279 },
    RegionEntry { code: *b"AO", flags: 0, zones: 7, zones_len: 1, default_zone: 0, zh: 301, en: 311 },
    RegionEntry { code: *b"AQ", flags: 0, zones: 8, zones_len: 10, default_zone: 0, zh: 504, en: 514 },
    RegionEntry { code: *b"AR", flags: 1, zones: 18, zones_len: 12, default_zone: 0, zh: 848, en: 858 },
    RegionEntry { code: *b"AS", flags: 1, zones: 30, zones_len: 1, default_zone: 0, zh: 886, en: 902 },
    RegionEntry { code: *b"AT", flags: 0, zones: 31, zones_len: 1, default_zone: 0, zh: 931, en: 941 },
    RegionEntry { code: *b"AU", flags: 1, zones: 32, zones_len: 12, default_zone: 4, zh: 1172, en: 1185 },
    RegionEntry { code: *b"AW", flags: 0, zones: 44, zones_len: 1, default_zone: 0, zh: 1209, en: 1219 },
    RegionEntry { code: *b"AX", flags: 0, zones: 45, zones_len: 1, default_zone: 0, zh: 1242, en: 1255 },
    RegionEntry { code: *b"AZ", flags: 0, zones: 46, zones_len: 1, default_zone: 0, zh: 1280, en: 1293 },
    RegionEntry { code: *b"BA", flags: 0, zones: 47, zones_len: 1, default_zone: 0, zh: 1320, en: 1351 },
    RegionEntry { code: *b"BB", flags: 1, zones: 48, zones_len: 1, default_zone: 0, zh: 1389, en: 1402 },
    RegionEntry { code: *b"BD", flags: 1, zones: 49, zones_len: 1, default_zone: 0, zh: 1422, en: 1435 },
    RegionEntry { code: *b"BE", flags: 0, zones: 50, zones_len: 1, default_zone: 0, zh: 1462, en: 1472 },
    RegionEntry { code: *b"BF", flags: 0, zones: 51, zones_len: 1, default_zone: 0, zh: 1499, en: 1515 },
    RegionEntry { code: *b"BG", flags: 0, zones: 52, zones_len: 1, default_zone: 0, zh: 1541, en: 1554 },
    RegionEntry { code: *b"BH", flags: 1, zones: 53, zones_len: 1, default_zone: 0, zh: 1576, en: 1583 },
    RegionEntry { code: *b"BI", flags: 0, zones: 54, zones_len: 1, default_zone: 0, zh: 1608, en: 1618 },
    RegionEntry { code: *b"BJ", flags: 0, zones: 55, zones_len: 1, default_zone: 0, zh: 1644, en: 1651 },
    RegionEntry { code: *b"BL", flags: 0, zones: 56, zones_len: 1, default_zone: 0, zh: 1679, en: 1695 },
    RegionEntry { code: *b"BM", flags: 1, zones: 57, zones_len: 1, default_zone: 0, zh: 1728, en: 1738 },
    RegionEntry { code: *b"BN", flags: 1, zones: 58, zones_len: 1, default_zone: 0, zh: 1758, en: 1765 },
    RegionEntry { code: *b"BO", flags: 1, zones: 59, zones_len: 1, default_zone: 0, zh: 1787, en: 1800 },
    RegionEntry { code: *b"BQ", flags: 0, zones: 60, zones_len: 1, default_zone: 0, zh: 1827, en: 1846 },
    RegionEntry { code: *b"BR", flags: 0, zones: 61, zones_len: 16, default_zone: 7, zh: 2138, en: 2145 },
    RegionEntry { code: *b"BS", flags: 1, zones: 77, zones_len: 1, default_zone: 0, zh: 2167, en: 2177 },
    RegionEntry { code: *b"BT", flags: 1, zones: 78, zones_len: 1, default_zone: 0, zh: 2198, en: 2205 },
    RegionEntry { code: *b"BV", flags: 0, zones: 79, zones_len: 1, default_zone: 0, zh: 2216, en: 2226 },
    RegionEntry { code: *b"BW", flags: 0, zones: 80, zones_len: 1, default_zone: 0, zh: 2256, en: 2269 },
    RegionEntry { code: *b"BY", flags: 0, zones: 81, zones_len: 1, default_zone: 0, zh: 2291, en: 2304 },
    RegionEntry { code: *b"BZ", flags: 0, zones: 82, zones_len: 1, default_zone: 0, zh: 2327, en: 2337 },
    RegionEntry { code: *b"CA", flags: 1, zones: 83, zones_len: 23, default_zone: 6, zh: 2754, en: 2764 },
    RegionEntry { code: *b"CC", flags: 0, zones: 106, zones_len: 1, default_zone: 0, zh: 2784, en: 2812 },
    RegionEntry { code: *b"CD", flags: 0, zones: 107, zones_len: 2, default_zone: 0, zh: 2870, en: 2886 },
    RegionEntry { code: *b"CF", flags: 0, zones: 109, zones_len: 1, default_zone: 0, zh: 2917, en: 2933 },
    RegionEntry { code: *b"CG", flags: 0, zones: 110, zones_len: 1, default_zone: 0, zh: 2977, en: 2993 },
    RegionEntry { code: *b"CH", flags: 0, zones: 111, zones_len: 1, default_zone: 0, zh: 3027, en: 3034 },
    RegionEntry { code: *b"CI", flags: 0, zones: 112, zones_len: 1, default_zone: 0, zh: 3061, en: 3074 },
    RegionEntry { code: *b"CK", flags: 0, zones: 113, zones_len: 1, default_zone: 0, zh: 3109, en: 3122 },
    RegionEntry { code: *b"CL", flags: 1, zones: 114, zones_len: 4, default_zone: 0, zh: 3206, en: 3213 },
    RegionEntry { code: *b"CM", flags: 0, zones: 118, zones_len: 1, default_zone: 0, zh: 3233, en: 3243 },
    RegionEntry { code: *b"CN", flags: 0, zones: 119, zones_len: 2, default_zone: 0, zh: 3278, en: 3291 },
    RegionEntry { code: *b"CO", flags: 1, zones: 121, zones_len: 1, default_zone: 0, zh: 3321, en: 3334 },
    RegionEntry { code: *b"CR", flags: 1, zones: 122, zones_len: 1, default_zone: 0, zh: 3362, en: 3378 },
    RegionEntry { code: *b"CU", flags: 1, zones: 123, zones_len: 1, default_zone: 0, zh: 3404, en: 3411 },
    RegionEntry { code: *b"CV", flags: 0, zones: 124, zones_len: 1, default_zone: 0, zh: 3436, en: 3446 },
    RegionEntry { code: *b"CW", flags: 0, zones: 125, zones_len: 1, default_zone: 0, zh: 3473, en: 3483 },
    RegionEntry { code: *b"CX", flags: 0, zones: 126, zones_len: 1, default_zone: 0, zh: 3509, en: 3519 },
    RegionEntry { code: *b"CY", flags: 1, zones: 127, zones_len: 2, default_zone: 0, zh: 3564, en: 3577 },
    RegionEntry { code: *b"CZ", flags: 0, zones: 129, zones_len: 1, default_zone: 0, zh: 3598, en: 3605 },
    RegionEntry { code: *b"DE", flags: 0, zones: 130, zones_len: 2, default_zone: 0, zh: 3643, en: 3650 },
    RegionEntry { code: *b"DJ", flags: 1, zones: 132, zones_len: 1, default_zone: 0, zh: 3674, en: 3684 },
    RegionEntry { code: *b"DK", flags: 0, zones: 133, zones_len: 1, default_zone: 0, zh: 3711, en: 3718 },
    RegionEntry { code: *b"DM", flags: 1, zones: 134, zones_len: 1, default_zone: 0, zh: 3743, en: 3756 },
    RegionEntry { code: *b"DO", flags: 1, zones: 135, zones_len: 1, default_zone: 0, zh: 3787, en: 3809 },
    RegionEntry { code: *b"DZ", flags: 1, zones: 136, zones_len: 1, default_zone: 0, zh: 3843, en: 3859 },
    RegionEntry { code: *b"EC", flags: 1, zones: 137, zones_len: 2, default_zone: 0, zh: 3903, en: 3916 },
    RegionEntry { code: *b"EE", flags: 0, zones: 139, zones_len: 1, default_zone: 0, zh: 3939, en: 3952 },
    RegionEntry { code: *b"EG", flags: 1, zones: 140, zones_len: 1, default_zone: 0, zh: 3973, en: 3980 },
    RegionEntry { code: *b"EH", flags: 1, zones: 141, zones_len: 1, default_zone: 0, zh: 4002, en: 4015 },
    RegionEntry { code: *b"ER", flags: 1, zones: 142, zones_len: 1, default_zone: 0, zh: 4044, en: 4060 },
    RegionEntry { code: *b"ES", flags: 0, zones: 143, zones_len: 3, default_zone: 0, zh: 4111, en: 4121 },
    RegionEntry { code: *b"ET", flags: 1, zones: 146, zones_len: 1, default_zone: 0, zh: 4146, en: 4162 },
    RegionEntry { code: *b"FI", flags: 0, zones: 147, zones_len: 1, default_zone: 0, zh: 4187, en: 4194 },
    RegionEntry { code: *b"FJ", flags: 1, zones: 148, zones_len: 1, default_zone: 0, zh: 4215, en: 4222 },
    RegionEntry { code: *b"FK", flags: 0, zones: 149, zones_len: 1, default_zone: 0, zh: 4244, en: 4260 },
    RegionEntry { code: *b"FM", flags: 1, zones: 150, zones_len: 3, default_zone: 1, zh: 4322, en: 4341 },
    RegionEntry { code: *b"FO", flags: 0, zones: 153, zones_len: 1, default_zone: 0, zh: 4367, en: 4380 },
    RegionEntry { code: *b"FR", flags: 0, zones: 154, zones_len: 1, default_zone: 0, zh: 4407, en: 4414 },
    RegionEntry { code: *b"GA", flags: 0, zones: 155, zones_len: 1, default_zone: 0, zh: 4439, en: 4446 },
    RegionEntry { code: *b"GB", flags: 0, zones: 156, zones_len: 1, default_zone: 0, zh: 4466, en: 4473 },
    RegionEntry { code: *b"GD", flags: 1, zones: 157, zones_len: 1, default_zone: 0, zh: 4504, en: 4517 },
    RegionEntry { code: *b"GE", flags: 0, zones: 158, zones_len: 1, default_zone: 0, zh: 4538, en: 4551 },
    RegionEntry { code: *b"GF", flags: 0, zones: 159, zones_len: 1, default_zone: 0, zh: 4575, en: 4591 },
    RegionEntry { code: *b"GG", flags: 0, zones: 160, zones_len: 1, default_zone: 0, zh: 4621, en: 4631 },
    RegionEntry { code: *b"GH", flags: 1, zones: 161, zones_len: 1, default_zone: 0, zh: 4653, en: 4660 },
    RegionEntry { code: *b"GI", flags: 0, zones: 162, zones_len: 1, default_zone: 0, zh: 4683, en: 4696 },
    RegionEntry { code: *b"GL", flags: 0, zones: 163, zones_len: 4, default_zone: 0, zh: 4775, en: 4785 },
    RegionEntry { code: *b"GM", flags: 1, zones: 167, zones_len: 1, default_zone: 0, zh: 4809, en: 4819 },
    RegionEntry { code: *b"GN", flags: 0, zones: 168, zones_len: 1, default_zone: 0, zh: 4841, en: 4851 },
    RegionEntry { code: *b"GP", flags: 0, zones: 169, zones_len: 1, default_zone: 0, zh: 4877, en: 4890 },
    RegionEntry { code: *b"GQ", flags: 0, zones: 170, zones_len: 1, default_zone: 0, zh: 4915, en: 4931 },
    RegionEntry { code: *b"GR", flags: 1, zones: 171, zones_len: 1, default_zone: 0, zh: 4963, en: 4970 },
    RegionEntry { code: *b"GS", flags: 0, zones: 172, zones_len: 1, default_zone: 0, zh: 5000, en: 5034 },
    RegionEntry { code: *b"GT", flags: 1, zones: 173, zones_len: 1, default_zone: 0, zh: 5084, en: 5097 },
    RegionEntry { code: *b"GU", flags: 1, zones: 174, zones_len: 1, default_zone: 0, zh: 5120, en: 5127 },
    RegionEntry { code: *b"GW", flags: 0, zones: 175, zones_len: 1, default_zone: 0, zh: 5146, en: 5162 },
    RegionEntry { code: *b"GY", flags: 1, zones: 176, zones_len: 1, default_zone: 0, zh: 5191, en: 5201 },
    RegionEntry { code: *b"HK", flags: 1, zones: 177, zones_len: 1, default_zone: 0, zh: 5223, en: 5230 },
    RegionEntry { code: *b"HM", flags: 0, zones: 178, zones_len: 1, default_zone: 0, zh: 5240, en: 5271 },
    RegionEntry { code: *b"HN", flags: 1, zones: 179, zones_len: 1, default_zone: 0, zh: 5316, en: 5329 },
    RegionEntry { code: *b"HR", flags: 0, zones: 180, zones_len: 1, default_zone: 0, zh: 5352, en: 5365 },
    RegionEntry { code: *b"HT", flags: 0, zones: 181, zones_len: 1, default_zone: 0, zh: 5396, en: 5403 },
    RegionEntry { code: *b"HU", flags: 0, zones: 182, zones_len: 1, default_zone: 0, zh: 5425, en: 5435 },
    RegionEntry { code: *b"ID", flags: 0, zones: 183, zones_len: 4, default_zone: 0, zh: 5499, en: 5515 },
    RegionEntry { code: *b"IE", flags: 0, zones: 187, zones_len: 1, default_zone: 0, zh: 5539, en: 5549 },
    RegionEntry { code: *b"IL", flags: 0, zones: 188, zones_len: 1, default_zone: 0, zh: 5572, en: 5582 },
    RegionEntry { code: *b"IM", flags: 0, zones: 189, zones_len: 1, default_zone: 0, zh: 5608, en: 5618 },
    RegionEntry { code: *b"IN", flags: 1, zones: 190, zones_len: 1, default_zone: 0, zh: 5643, en: 5650 },
    RegionEntry { code: *b"IO", flags: 0, zones: 191, zones_len: 1, default_zone: 0, zh: 5670, en: 5686 },
    RegionEntry { code: *b"IQ", flags: 1, zones: 192, zones_len: 1, default_zone: 0, zh: 5718, en: 5728 },
    RegionEntry { code: *b"IR", flags: 0, zones: 193, zones_len: 1, default_zone: 0, zh: 5745, en: 5752 },
    RegionEntry { code: *b"IS", flags: 0, zones: 194, zones_len: 1, default_zone: 0, zh: 5776, en: 5783 },
    RegionEntry { code: *b"IT", flags: 0, zones: 195, zones_len: 1, default_zone: 0, zh: 5803, en: 5813 },
    RegionEntry { code: *b"JE", flags: 0, zones: 196, zones_len: 1, default_zone: 0, zh: 5833, en: 5843 },
    RegionEntry { code: *b"JM", flags: 1, zones: 197, zones_len: 1, default_zone: 0, zh: 5866, en: 5876 },
    RegionEntry { code: *b"JO", flags: 1, zones: 198, zones_len: 1, default_zone: 0, zh: 5895, en: 5902 },
    RegionEntry { code: *b"JP", flags: 0, zones: 199, zones_len: 1, default_zone: 0, zh: 5920, en: 5927 },
    RegionEntry { code: *b"KE", flags: 0, zones: 200, zones_len: 1, default_zone: 0, zh: 5948, en: 5958 },
    RegionEntry { code: *b"KG", flags: 0, zones: 201, zones_len: 1, default_zone: 0, zh: 5977, en: 5996 },
    RegionEntry { code: *b"KH", flags: 1, zones: 202, zones_len: 1, default_zone: 0, zh: 6023, en: 6033 },
    RegionEntry { code: *b"KI", flags: 1, zones: 203, zones_len: 3, default_zone: 0, zh: 6091, en: 6104 },
    RegionEntry { code: *b"KM", flags: 0, zones: 206, zones_len: 1, default_zone: 0, zh: 6127, en: 6137 },
    RegionEntry { code: *b"KN", flags: 1, zones: 207, zones_len: 1, default_zone: 0, zh: 6162, en: 6184 },
    RegionEntry { code: *b"KP", flags: 1, zones: 208, zones_len: 1, default_zone: 0, zh: 6217, en: 6224 },
    RegionEntry { code: *b"KR", flags: 1, zones: 209, zones_len: 1, default_zone: 0, zh: 6247, en: 6254 },
    RegionEntry { code: *b"KW", flags: 1, zones: 210, zones_len: 1, default_zone: 0, zh: 6278, en: 6288 },
    RegionEntry { code: *b"KY", flags: 1, zones: 211, zones_len: 1, default_zone: 0, zh: 6310, en: 6323 },
    RegionEntry { code: *b"KZ", flags: 0, zones: 212, zones_len: 7, default_zone: 0, zh: 6424, en: 6440 },
    RegionEntry { code: *b"LA", flags: 0, zones: 219, zones_len: 1, default_zone: 0, zh: 6466, en: 6473 },
    RegionEntry { code: *b"LB", flags: 1, zones: 220, zones_len: 1, default_zone: 0, zh: 6490, en: 6500 },
    RegionEntry { code: *b"LC", flags: 1, zones: 221, zones_len: 1, default_zone: 0, zh: 6525, en: 6538 },
    RegionEntry { code: *b"LI", flags: 0, zones: 222, zones_len: 1, default_zone: 0, zh: 6561, en: 6577 },
    RegionEntry { code: *b"LK", flags: 0, zones: 223, zones_len: 1, default_zone: 0, zh: 6604, en: 6617 },
    RegionEntry { code: *b"LR", flags: 1, zones: 224, zones_len: 1, default_zone: 0, zh: 6643, en: 6656 },
    RegionEntry { code: *b"LS", flags: 1, zones: 225, zones_len: 1, default_zone: 0, zh: 6678, en: 6688 },
    RegionEntry { code: *b"LT", flags: 0, zones: 226, zones_len: 1, default_zone: 0, zh: 6711, en: 6721 },
    RegionEntry { code: *b"LU", flags: 0, zones: 227, zones_len: 1, default_zone: 0, zh: 6749, en: 6759 },
    RegionEntry { code: *b"LV", flags: 0, zones: 228, zones_len: 1, default_zone: 0, zh: 6782, en: 6795 },
    RegionEntry { code: *b"LY", flags: 1, zones: 229, zones_len: 1, default_zone: 0, zh: 6817, en: 6827 },
    RegionEntry { code: *b"MA", flags: 0, zones: 230, zones_len: 1, default_zone: 0, zh: 6851, en: 6861 },
    RegionEntry { code: *b"MC", flags: 0, zones: 231, zones_len: 1, default_zone: 0, zh: 6883, en: 6893 },
    RegionEntry { code: *b"MD", flags: 0, zones: 232, zones_len: 1, default_zone: 0, zh: 6916, en: 6929 },
    RegionEntry { code: *b"ME", flags: 0, zones: 233, zones_len: 1, default_zone: 0, zh: 6954, en: 6961 },
    RegionEntry { code: *b"MF", flags: 0, zones: 234, zones_len: 1, default_zone: 0, zh: 6988, en: 7004 },
    RegionEntry { code: *b"MG", flags: 0, zones: 235, zones_len: 1, default_zone: 0, zh: 7035, en: 7051 },
    RegionEntry { code: *b"MH", flags: 1, zones: 236, zones_len: 2, default_zone: 0, zh: 7095, en: 7111 },
    RegionEntry { code: *b"MK", flags: 0, zones: 238, zones_len: 1, default_zone: 0, zh: 7142, en: 7155 },
    RegionEntry { code: *b"ML", flags: 0, zones: 239, zones_len: 1, default_zone: 0, zh: 7185, en: 7192 },
    RegionEntry { code: *b"MM", flags: 0, zones: 240, zones_len: 1, default_zone: 0, zh: 7209, en: 7216 },
    RegionEntry { code: *b"MN", flags: 0, zones: 241, zones_len: 2, default_zone: 0, zh: 7259, en: 7266 },
    RegionEntry { code: *b"MO", flags: 1, zones: 243, zones_len: 1, default_zone: 0, zh: 7286, en: 7293 },
    RegionEntry { code: *b"MP", flags: 1, zones: 244, zones_len: 1, default_zone: 0, zh: 7314, en: 7336 },
    RegionEntry { code: *b"MQ", flags: 0, zones: 245, zones_len: 1, default_zone: 0, zh: 7380, en: 7393 },
    RegionEntry { code: *b"MR", flags: 1, zones: 246, zones_len: 1, default_zone: 0, zh: 7422, en: 7438 },
    RegionEntry { code: *b"MS", flags: 0, zones: 247, zones_len: 1, default_zone: 0, zh: 7468, en: 7484 },
    RegionEntry { code: *b"MT", flags: 0, zones: 248, zones_len: 1, default_zone: 0, zh: 7508, en: 7518 },
    RegionEntry { code: *b"MU", flags: 0, zones: 249, zones_len: 1, default_zone: 0, zh: 7541, en: 7554 },
    RegionEntry { code: *b"MV", flags: 0, zones: 250, zones_len: 1, default_zone: 0, zh: 7580, en: 7593 },
    RegionEntry { code: *b"MW", flags: 1, zones: 251, zones_len: 1, default_zone: 0, zh: 7618, en: 7628 },
    RegionEntry { code: *b"MX", flags: 1, zones: 252, zones_len: 12, default_zone: 0, zh: 7852, en: 7862 },
    RegionEntry { code: *b"MY", flags: 1, zones: 264, zones_len: 2, default_zone: 0, zh: 7900, en: 7913 },
    RegionEntry { code: *b"MZ", flags: 0, zones: 266, zones_len: 1, default_zone: 0, zh: 7936, en: 7949 },
    RegionEntry { code: *b"NA", flags: 1, zones: 267, zones_len: 1, default_zone: 0, zh: 7976, en: 7989 },
    RegionEntry { code: *b"NC", flags: 0, zones: 268, zones_len: 1, default_zone: 0, zh: 8012, en: 8031 },
    RegionEntry { code: *b"NE", flags: 0, zones: 269, zones_len: 1, default_zone: 0, zh: 8059, en: 8069 },
    RegionEntry { code: *b"NF", flags: 0, zones: 270, zones_len: 1, default_zone: 0, zh: 8091, en: 8104 },
    RegionEntry { code: *b"NG", flags: 0, zones: 271, zones_len: 1, default_zone: 0, zh: 8132, en: 8145 },
    RegionEntry { code: *b"NI", flags: 1, zones: 272, zones_len: 1, default_zone: 0, zh: 8169, en: 8182 },
    RegionEntry { code: *b"NL", flags: 0, zones: 273, zones_len: 1, default_zone: 0, zh: 8209, en: 8216 },
    RegionEntry { code: *b"NO", flags: 0, zones: 274, zones_len: 1, default_zone: 0, zh: 8240, en: 8247 },
    RegionEntry { code: *b"NP", flags: 0, zones: 275, zones_len: 1, default_zone: 0, zh: 8269, en: 8279 },
    RegionEntry { code: *b"NR", flags: 0, zones: 276, zones_len: 1, default_zone: 0, zh: 8299, en: 8306 },
    RegionEntry { code: *b"NU", flags: 0, zones: 277, zones_len: 1, default_zone: 0, zh: 8325, en: 8332 },
    RegionEntry { code: *b"NZ", flags: 1, zones: 278, zones_len: 2, default_zone: 0, zh: 8370, en: 8380 },
    RegionEntry { code: *b"OM", flags: 1, zones: 280, zones_len: 1, default_zone: 0, zh: 8404, en: 8411 },
    RegionEntry { code: *b"PA", flags: 1, zones: 281, zones_len: 1, default_zone: 0, zh: 8431, en: 8441 },
    RegionEntry { code: *b"PE", flags: 1, zones: 282, zones_len: 1, default_zone: 0, zh: 8461, en: 8468 },
    RegionEntry { code: *b"PF", flags: 0, zones: 283, zones_len: 3, default_zone: 0, zh: 8522, en: 8544 },
    RegionEntry { code: *b"PG", flags: 1, zones: 286, zones_len: 2, default_zone: 0, zh: 8603, en: 8625 },
    RegionEntry { code: *b"PH", flags: 1, zones: 288, zones_len: 1, default_zone: 0, zh: 8654, en: 8664 },
    RegionEntry { code: *b"PK", flags: 1, zones: 289, zones_len: 1, default_zone: 0, zh: 8689, en: 8702 },
    RegionEntry { code: *b"PL", flags: 0, zones: 290, zones_len: 1, default_zone: 0, zh: 8725, en: 8732 },
    RegionEntry { code: *b"PM", flags: 0, zones: 291, zones_len: 1, default_zone: 0, zh: 8756, en: 8787 },
    RegionEntry { code: *b"PN", flags: 0, zones: 292, zones_len: 1, default_zone: 0, zh: 8826, en: 8845 },
    RegionEntry { code: *b"PR", flags: 1, zones: 293, zones_len: 1, default_zone: 0, zh: 8882, en: 8895 },
    RegionEntry { code: *b"PS", flags: 1, zones: 294, zones_len: 2, default_zone: 0, zh: 8929, en: 8948 },
    RegionEntry { code: *b"PT", flags: 0, zones: 296, zones_len: 3, default_zone: 0, zh: 9019, en: 9029 },
    RegionEntry { code: *b"PW", flags: 1, zones: 299, zones_len: 1, default_zone: 0, zh: 9052, en: 9059 },
    RegionEntry { code: *b"PY", flags: 1, zones: 300, zones_len: 1, default_zone: 0, zh: 9082, en: 9092 },
    RegionEntry { code: *b"QA", flags: 1, zones: 301, zones_len: 1, default_zone: 0, zh: 9112, en: 9122 },
    RegionEntry { code: *b"RE", flags: 0, zones: 302, zones_len: 1, default_zone: 0, zh: 9143, en: 9153 },
    RegionEntry { code: *b"RO", flags: 0, zones: 303, zones_len: 1, default_zone: 0, zh: 9179, en: 9192 },
    RegionEntry { code: *b"RS", flags: 0, zones: 304, zones_len: 1, default_zone: 0, zh: 9216, en: 9229 },
    RegionEntry { code: *b"RU", flags: 0, zones: 305, zones_len: 26, default_zone: 1, zh: 9622, en: 9632 },
    RegionEntry { code: *b"RW", flags: 0, zones: 331, zones_len: 1, default_zone: 0, zh: 9653, en: 9663 },
    RegionEntry { code: *b"SA", flags: 1, zones: 332, zones_len: 1, default_zone: 0, zh: 9682, en: 9698 },
    RegionEntry { code: *b"SB", flags: 1, zones: 333, zones_len: 1, default_zone: 0, zh: 9731, en: 9747 },
    RegionEntry { code: *b"SC", flags: 0, zones: 334, zones_len: 1, default_zone: 0, zh: 9775, en: 9785 },
    RegionEntry { code: *b"SD", flags: 1, zones: 335, zones_len: 1, default_zone: 0, zh: 9812, en: 9819 },
    RegionEntry { code: *b"SE", flags: 0, zones: 336, zones_len: 1, default_zone: 0, zh: 9842, en: 9849 },
    RegionEntry { code: *b"SG", flags: 1, zones: 337, zones_len: 1, default_zone: 0, zh: 9871, en: 9881 },
    RegionEntry { code: *b"SH", flags: 0, zones: 338, zones_len: 1, default_zone: 0, zh: 9910, en: 9923 },
    RegionEntry { code: *b"SI", flags: 0, zones: 339, zones_len: 1, default_zone: 0, zh: 9951, en: 9967 },
    RegionEntry { code: *b"SJ", flags: 0, zones: 340, zones_len: 1, default_zone: 0, zh: 9996, en: 10021 },
    RegionEntry { code: *b"SK", flags: 0, zones: 341, zones_len: 1, default_zone: 0, zh: 10060, en: 10073 },
    RegionEntry { code: *b"SL", flags: 1, zones: 342, zones_len: 1, default_zone: 0, zh: 10098, en: 10111 },
    RegionEntry { code: *b"SM", flags: 0, zones: 343, zones_len: 1, default_zone: 0, zh: 10142, en: 10155 },
    RegionEntry { code: *b"SN", flags: 0, zones: 344, zones_len: 1, default_zone: 0, zh: 10179, en: 10192 },
    RegionEntry { code: *b"SO", flags: 1, zones: 345, zones_len: 1, default_zone: 0, zh: 10217, en: 10227 },
    RegionEntry { code: *b"SR", flags: 0, zones: 346, zones_len: 1, default_zone: 0, zh: 10254, en: 10264 },
    RegionEntry { code: *b"SS", flags: 1, zones: 347, zones_len: 1, default_zone: 0, zh: 10285, en: 10295 },
    RegionEntry { code: *b"ST", flags: 0, zones: 348, zones_len: 1, default_zone: 0, zh: 10323, en: 10348 },
    RegionEntry { code: *b"SV", flags: 1, zones: 349, zones_len: 1, default_zone: 0, zh: 10391, en: 10404 },
    RegionEntry { code: *b"SX", flags: 0, zones: 350, zones_len: 1, default_zone: 0, zh: 10438, en: 10454 },
    RegionEntry { code: *b"SY", flags: 1, zones: 351, zones_len: 1, default_zone: 0, zh: 10481, en: 10491 },
    RegionEntry { code: *b"SZ", flags: 1, zones: 352, zones_len: 1, default_zone: 0, zh: 10512, en: 10525 },
    RegionEntry { code: *b"TC", flags: 1, zones: 353, zones_len: 1, default_zone: 0, zh: 10553, en: 10581 },
    RegionEntry { code: *b"TD", flags: 1, zones: 354, zones_len: 1, default_zone: 0, zh: 10620, en: 10627 },
    RegionEntry { code: *b"TF", flags: 0, zones: 355, zones_len: 1, default_zone: 0, zh: 10649, en: 10668 },
    RegionEntry { code: *b"TG", flags: 0, zones: 356, zones_len: 1, default_zone: 0, zh: 10708, en: 10715 },
    RegionEntry { code: *b"TH", flags: 0, zones: 357, zones_len: 1, default_zone: 0, zh: 10733, en: 10740 },
    RegionEntry { code: *b"TJ", flags: 0, zones: 358, zones_len: 1, default_zone: 0, zh: 10763, en: 10779 },
    RegionEntry { code: *b"TK", flags: 0, zones: 359, zones_len: 1, default_zone: 0, zh: 10806, en: 10816 },
    RegionEntry { code: *b"TL", flags: 0, zones: 360, zones_len: 1, default_zone: 0, zh: 10834, en: 10844 },
    RegionEntry { code: *b"TM", flags: 0, zones: 361, zones_len: 1, default_zone: 0, zh: 10870, en: 10886 },
    RegionEntry { code: *b"TN", flags: 1, zones: 362, zones_len: 1, default_zone: 0, zh: 10912, en: 10922 },
    RegionEntry { code: *b"TO", flags: 1, zones: 363, zones_len: 1, default_zone: 0, zh: 10948, en: 10955 },
    RegionEntry { code: *b"TR", flags: 0, zones: 364, zones_len: 1, default_zone: 0, zh: 10977, en: 10987 },
    RegionEntry { code: *b"TT", flags: 1, zones: 365, zones_len: 1, default_zone: 0, zh: 11018, en: 11043 },
    RegionEntry { code: *b"TV", flags: 0, zones: 366, zones_len: 1, default_zone: 0, zh: 11078, en: 11088 },
    RegionEntry { code: *b"TW", flags: 1, zones: 367, zones_len: 1, default_zone: 0, zh: 11107, en: 11114 },
    RegionEntry { code: *b"TZ", flags: 0, zones: 368, zones_len: 1, default_zone: 0, zh: 11142, en: 11155 },
    RegionEntry { code: *b"UA", flags: 0, zones: 369, zones_len: 2, default_zone: 1, zh: 11194, en: 11204 },
    RegionEntry { code: *b"UG", flags: 0, zones: 371, zones_len: 1, default_zone: 0, zh: 11227, en: 11237 },
    RegionEntry { code: *b"UM", flags: 1, zones: 372, zones_len: 2, default_zone: 0, zh: 11272, en: 11297 },
    RegionEntry { code: *b"US", flags: 1, zones: 374, zones_len: 29, default_zone: 0, zh: 11918, en: 11925 },
    RegionEntry { code: *b"UY", flags: 1, zones: 403, zones_len: 1, default_zone: 0, zh: 11958, en: 11968 },
    RegionEntry { code: *b"UZ", flags: 0, zones: 404, zones_len: 2, default_zone: 1, zh: 12005, en: 12024 },
    RegionEntry { code: *b"VA", flags: 0, zones: 406, zones_len: 1, default_zone: 0, zh: 12050, en: 12060 },
    RegionEntry { code: *b"VC", flags: 1, zones: 407, zones_len: 1, default_zone: 0, zh: 12092, en: 12123 },
    RegionEntry { code: *b"VE", flags: 1, zones: 408, zones_len: 1, default_zone: 0, zh: 12164, en: 12177 },
    RegionEntry { code: *b"VG", flags: 1, zones: 409, zones_len: 1, default_zone: 0, zh: 12203, en: 12225 },
    RegionEntry { code: *b"VI", flags: 1, zones: 410, zones_len: 1, default_zone: 0, zh: 12266, en: 12288 },
    RegionEntry { code: *b"VN", flags: 0, zones: 411, zones_len: 1, default_zone: 0, zh: 12325, en: 12332 },
    RegionEntry { code: *b"VU", flags: 1, zones: 412, zones_len: 1, default_zone: 0, zh: 12354, en: 12367 },
    RegionEntry { code: *b"WF", flags: 0, zones: 413, zones_len: 1, default_zone: 0, zh: 12390, en: 12412 },
    RegionEntry { code: *b"WS", flags: 1, zones: 414, zones_len: 1, default_zone: 0, zh: 12441, en: 12451 },
    RegionEntry { code: *b"YE", flags: 1, zones: 415, zones_len: 1, default_zone: 0, zh: 12467, en: 12474 },
    RegionEntry { code: *b"YT", flags: 0, zones: 416, zones_len: 1, default_zone: 0, zh: 12495, en: 12505 },
    RegionEntry { code: *b"ZA", flags: 0, zones: 417, zones_len: 1, default_zone: 0, zh: 12533, en: 12540 },
    RegionEntry { code: *b"ZM", flags: 1, zones: 418, zones_len: 1, default_zone: 0, zh: 12567, en: 12577 },
    RegionEntry { code: *b"ZW", flags: 0, zones: 419, zones_len: 1, default_zone: 0, zh: 12598, en: 12611 },
];

/// 界面文案，按键的字节序严格升序；键、简体中文、英文各是 `STRS` 里的偏移。
pub static MESSAGES: [MessageEntry; MESSAGE_COUNT] = [
    MessageEntry { key: 12620, zh: 12632, en: 12642 },
    MessageEntry { key: 12650, zh: 12661, en: 12668 },
    MessageEntry { key: 12675, zh: 12688, en: 12698 },
    MessageEntry { key: 12707, zh: 12717, en: 12724 },
    MessageEntry { key: 12730, zh: 12738, en: 12745 },
    MessageEntry { key: 12754, zh: 12765, en: 12772 },
    MessageEntry { key: 12779, zh: 12792, en: 12799 },
    MessageEntry { key: 12808, zh: 12821, en: 12828 },
    MessageEntry { key: 12837, zh: 12850, en: 12850 },
    MessageEntry { key: 12858, zh: 12871, en: 12871 },
    MessageEntry { key: 12884, zh: 12896, en: 12903 },
    MessageEntry { key: 12906, zh: 12918, en: 12925 },
    MessageEntry { key: 12928, zh: 12947, en: 12960 },
    MessageEntry { key: 12970, zh: 12989, en: 12996 },
    MessageEntry { key: 13006, zh: 13026, en: 13033 },
    MessageEntry { key: 13044, zh: 13067, en: 13074 },
    MessageEntry { key: 13088, zh: 13108, en: 13121 },
    MessageEntry { key: 13132, zh: 13149, en: 13156 },
    MessageEntry { key: 13164, zh: 13187, en: 13200 },
    MessageEntry { key: 13213, zh: 13233, en: 13246 },
    MessageEntry { key: 13256, zh: 13275, en: 13291 },
    MessageEntry { key: 13307, zh: 13325, en: 13332 },
    MessageEntry { key: 13341, zh: 13358, en: 13374 },
    MessageEntry { key: 13386, zh: 13412, en: 13425 },
    MessageEntry { key: 13434, zh: 13459, en: 13472 },
    MessageEntry { key: 13480, zh: 13496, en: 13503 },
    MessageEntry { key: 13510, zh: 13531, en: 13544 },
    MessageEntry { key: 13556, zh: 13580, en: 13593 },
    MessageEntry { key: 13601, zh: 13625, en: 13638 },
    MessageEntry { key: 13646, zh: 13672, en: 13679 },
    MessageEntry { key: 13684, zh: 13703, en: 13710 },
    MessageEntry { key: 13720, zh: 12792, en: 12799 },
    MessageEntry { key: 13735, zh: 13749, en: 13749 },
];

/// 英文下的显示序：地区在 `REGIONS` 里的下标，按英文名升序。
pub static ORDER_EN: [u8; REGION_COUNT] = [
    2, 5, 61, 10, 0, 7, 4, 8, 3, 9, 6, 13,
    12, 11, 15, 14, 31, 22, 18, 17, 35, 19, 36, 24,
    26, 32, 28, 16, 34, 33, 30, 238, 27, 21, 20, 23,
    116, 46, 37, 51, 29, 123, 40, 214, 105, 45, 47, 53,
    38, 48, 118, 41, 39, 44, 49, 97, 50, 52, 54, 55,
    43, 58, 57, 59, 60, 62, 64, 209, 87, 66, 63, 212,
    68, 71, 73, 70, 69, 74, 79, 174, 215, 75, 84, 78,
    56, 81, 82, 88, 83, 77, 86, 91, 90, 80, 85, 92,
    93, 98, 95, 96, 94, 99, 108, 104, 100, 107, 106, 101,
    103, 102, 109, 111, 113, 110, 112, 124, 114, 117, 122, 115,
    125, 134, 126, 131, 130, 135, 128, 132, 133, 147, 141, 155,
    157, 154, 144, 152, 142, 149, 150, 153, 245, 156, 72, 138,
    137, 146, 139, 151, 136, 158, 145, 159, 168, 167, 165, 160,
    170, 164, 161, 163, 169, 162, 120, 143, 148, 166, 171, 177,
    184, 182, 172, 175, 185, 173, 176, 180, 178, 183, 181, 186,
    188, 190, 191, 187, 243, 203, 192, 204, 189, 194, 202, 197,
    210, 201, 199, 89, 193, 205, 246, 121, 207, 67, 129, 25,
    198, 119, 127, 140, 179, 236, 195, 206, 200, 196, 42, 211,
    208, 227, 218, 228, 217, 220, 216, 219, 223, 225, 222, 221,
    213, 226, 224, 231, 239, 230, 229, 1, 76, 232, 233, 234,
    241, 235, 237, 240, 242, 65, 244, 247, 248,
];

/// 简体中文下的显示序：按中文名的拼音升序（同音按英文名）。
pub static ORDER_ZH: [u8; REGION_COUNT] = [
    5, 61, 2, 9, 1, 13, 171, 15, 101, 64, 68, 63,
    0, 7, 4, 3, 12, 11, 14, 147, 17, 175, 31, 177,
    185, 182, 22, 172, 30, 35, 26, 21, 148, 143, 24, 19,
    173, 108, 34, 181, 178, 28, 36, 16, 32, 20, 23, 33,
    105, 120, 87, 58, 56, 220, 216, 60, 59, 62, 66, 190,
    74, 73, 174, 79, 215, 140, 235, 70, 176, 69, 51, 71,
    84, 41, 39, 77, 83, 78, 48, 49, 80, 50, 86, 91,
    93, 124, 98, 121, 95, 165, 29, 210, 139, 96, 57, 115,
    117, 85, 92, 81, 37, 75, 116, 55, 248, 46, 186, 123,
    38, 97, 118, 43, 122, 114, 44, 52, 134, 131, 125, 126,
    130, 135, 132, 128, 187, 133, 191, 188, 141, 103, 154, 152,
    155, 157, 144, 142, 149, 245, 153, 150, 232, 231, 10, 239,
    146, 18, 151, 72, 145, 138, 136, 137, 158, 156, 159, 246,
    8, 89, 207, 168, 164, 167, 161, 163, 169, 162, 166, 184,
    180, 183, 113, 196, 42, 209, 243, 189, 202, 204, 54, 194,
    192, 25, 53, 208, 198, 119, 127, 203, 179, 236, 129, 201,
    199, 200, 212, 195, 206, 193, 205, 218, 217, 227, 228, 223,
    213, 225, 224, 221, 222, 226, 219, 242, 241, 90, 237, 27,
    230, 229, 233, 234, 67, 88, 65, 94, 197, 160, 170, 99,
    211, 111, 6, 244, 109, 106, 107, 102, 104, 100, 76, 238,
    112, 240, 247, 110, 214, 82, 45, 40, 47,
];

/// 英文下的字母索引：27 项，第 i 项是字母 A+i 在 `ORDER_EN` 里的起点（等于下一项即没有地区）。
pub static INDEX_EN: [u16; 27] = [
    0, 16, 36, 61, 65, 73, 81, 97, 102, 111, 115, 120,
    129, 151, 166, 167, 179, 180, 184, 217, 231, 240, 244, 246,
    246, 247, 249,
];

/// 简体中文下的字母索引：27 项，第 i 项是拼音首字母 A+i 在 `ORDER_ZH` 里的起点（等于下一项即没有地区）。
pub static INDEX_ZH: [u16; 27] = [
    0, 20, 48, 51, 57, 60, 72, 85, 94, 94, 105, 116,
    128, 154, 167, 167, 170, 170, 173, 199, 211, 211, 211, 220,
    229, 242, 249,
];
