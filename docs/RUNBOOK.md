# Ранбук: роутер GL-AXT1800 (OpenWrt + ratatosk)

Всё ниже снято с живого устройства (`ssh -i ~/.ssh/glaxt root@192.168.1.1`).
Команды не применяются автоматически — выполняйте по одному блоку и проверяйте результат.

---

## 1. Текущее состояние (снимок на момент аудита)

| Параметр | Значение |
|---|---|
| Модель / ОС | GL.iNet GL-AXT1800, OpenWrt 25.12.6 (`qualcommax/ipq60xx`) |
| VPN | `ratatosk 0.20.10`, режим `--tun`; **VLESS/TLS (TCP 443) → RUVDS → VLESS/TLS → Хельсинки** (двойной хоп, см. §12) |
| WAN | `192.168.0.10/24`, шлюз `192.168.0.1` → **двойной NAT** |
| IPv6 | на WAN только link-local → публичного IPv6 нет |
| Маршрут по умолчанию | `dev tun0` (full tunnel — весь исходящий трафик через VPN) |
| DNS | `dnsmasq`: `noresolv=1`, `list server '8.8.8.8'` — реальный резолвер через туннель (FakeDNS клиентам отключён) |
| Split-tunnel | **выключен** (`direct_suffix` убран) — всё, включая `.ru`, идёт через VPN |
| Сети | провод `br-lan` `192.168.1.0/24` (fail-open), WiFi `br-wifi` `192.168.2.0/24` (fail-closed) |
| Пробросы / UPnP / DDNS | отсутствуют |
| NAS | Synology `192.168.1.169` (провод); из LAN: `5000`, `5001`, `443` открыты, `22` закрыт |

Ключевой факт: **из WAN роутер недоступен** — зона `wan` в fw4 имеет `input REJECT`,
`forward drop`, разрешены только DHCPv6/ICMP. Открытые `uhttpd :80/:443` и
`dropbear :22` (оба на `0.0.0.0`) снаружи прикрыты фаерволом.

Политика утечек: при падении туннеля WiFi (`br-wifi`) не получает ничего (fail-closed),
провод (`br-lan`) ходит напрямую в WAN (fail-open). Подробнее — §9 и §11.

---

## 2. Быстрая проверка «что торчит наружу»

На роутере:

```sh
# кто слушает и на каких адресах (WAN-адрес 192.168.0.10 — это наружу)
netstat -tulnp | grep -v '127.0.0.1'

# зона WAN: должно быть input REJECT / forward DROP, без пробросов
uci show firewall | grep -E 'redirect|@zone|upnp'
```

Снаружи (телефон в мобильной сети, публичный адрес узнать у провайдера или на `192.168.0.1`):

```sh
nmap -Pn -p 22,53,80,443,5000,5001 <PUBLIC_IP>
```

Ожидаемо: все порты `filtered`/`closed`. Если что-то открыто — сначала смотреть `192.168.0.1`
(DMZ/проброс на этот роутер), а не сам OpenWrt.

---

## 3. Харденинг (3 независимых шага, каждый с откатом)

### 3.1 SSH: только по ключу

Сейчас: `dropbear.PasswordAuth='on'`, `RootPasswordAuth='on'`.
Спасает только фаервол. Вы уже ходите по ключу, поэтому пароли можно выключить.

```sh
# 1) убедиться, что ключ реально в authorized_keys и вход работает в отдельной сессии
cat /etc/dropbear/authorized_keys | wc -l

# 2) применить
uci set dropbear.main.PasswordAuth='off'
uci set dropbear.main.RootPasswordAuth='off'
uci set dropbear.main.PasswordLogin='off'
uci commit dropbear
/etc/init.d/dropbear restart

# 3) ПРОВЕРИТЬ, НЕ ЗАКРЫВАЯ ТЕКУЩУЮ СЕССИЮ:
#    ssh -i ~/.ssh/glaxt root@192.168.1.1 'true'
```

**Откат:**

```sh
uci set dropbear.main.PasswordAuth='on'
uci set dropbear.main.RootPasswordAuth='on'
uci commit dropbear && /etc/init.d/dropbear restart
```

Если ключ потерян и пароль выключен — только LAN + сброс/серийная консоль. Ключ имейте в двух местах.

### 3.2 LuCI: только HTTPS

Сейчас: `uhttpd.listen_http='0.0.0.0:80'`, `redirect_https='0'` — пароль админки
летает открытым текстом по Wi-Fi.

```sh
uci set uhttpd.main.redirect_https='1'
uci commit uhttpd
/etc/init.d/uhttpd restart
# проверка: http://192.168.1.1 должен редиректить на https://
curl -sI http://192.168.1.1 | head -3
```

**Откат:** `uci set uhttpd.main.redirect_https='0'; uci commit uhttpd; /etc/init.d/uhttpd restart`

Заодно: сменить пароль root на длинный (он же от LuCI) — `passwd`.

### 3.3 dnsmasq: слушать только LAN и loopback

Сейчас `dnsmasq` слушает и WAN-адрес `192.168.0.10:53`, и `tun0:53`, при `bind-dynamic`.
Из интернета недостижимо (input REJECT), но это лишняя поверхность.

```sh
# поведение по умолчанию (для отката)
uci get dhcp.@dnsmasq[0].interface 2>/dev/null
uci get dhcp.@dnsmasq[0].notinterface 2>/dev/null

uci add_list dhcp.@dnsmasq[0].interface='loopback'
uci add_list dhcp.@dnsmasq[0].interface='lan'
uci commit dhcp
/etc/init.d/dnsmasq restart

# проверка: не должно быть 192.168.0.10:53 и 172.18.0.1:53
netstat -tulnp | grep ':53'
# и имена всё ещё резолвятся с LAN-клиента:
dig +short @192.168.1.1 example.com
```

Важно: `/etc/resolv.conf` на роутере указывает напрямую на `198.18.0.2`, поэтому
собственное разрешение имён ratatosk и `ratatosk-failover` от этого шага не зависит.

**Откат:** `uci del_list dhcp.@dnsmasq[0].interface='loopback'; uci del_list dhcp.@dnsmasq[0].interface='lan'; uci commit dhcp; /etc/init.d/dnsmasq restart`

### 3.4 Rebind-защита — только после теста, осторожно

`rebind_protection='0'` сейчас выключена. Включать **не спешите**: ответы FakeDNS
(`198.18.0.0/15`) могут попасть под фильтр, и тогда DNS перестанет работать целиком.

```sh
# на клиенте до изменения — эталон
dig +short @192.168.1.1 example.com      # сейчас 198.18.x.x

uci set dhcp.@dnsmasq[0].rebind_protection='1'
uci commit dhcp && /etc/init.d/dnsmasq restart
dig +short @192.168.1.1 example.com      # если пусто/SERVFAIL — сразу откат
```

**Откат:** `uci set dhcp.@dnsmasq[0].rebind_protection='0'; uci commit dhcp; /etc/init.d/dnsmasq restart`

---

## 4. Доступ к Synology извне

Проброс порта по классике здесь **не работает без вмешательства на `192.168.0.1`**,
а публичный IPv4 у провайдера не подтверждён (возможен CGNAT). Публичного IPv6 тоже нет.

### Вариант A — Tailscale на NAS (рекомендуется)

1. Package Center → Tailscale → установить, войти в аккаунт.
2. Клиент на телефоне/ноуте → входите в тот же tailnet.
3. Доступ: `http://<tailscale-ip-nas>:5000` или `<hostname>.<tailnet>.ts.net`, SSH по tailnet-IP.

Почему подходит: исходящее соединение, проброс не нужен, двойной NAT не мешает.
NAS в вашей схеме ходит напрямую через WAN (правило `Allow-NAS-direct`), так что
туннель на его стабильность не влияет. Минус — возможная потеря прямого соединения
и работа через DERP-релей (медленнее).

### Вариант B — QuickConnect (штатный)

Включается в DSM: Control Panel → External Access → QuickConnect. Работает без проброса,
но трафик идёт через серверы Synology: медленно и с зависимостью от третьей стороны.

### Вариант C — обратный SSH-туннель на ваш VPS

У вас уже есть выходы `94.237.118.204` и `195.60.237.42`. С NAS:

```sh
ssh -N -R 127.0.0.1:2222:localhost:22 user@94.237.118.204
```

На VPS пробросить локально: `ssh -L 5000:localhost:5000 ...` через этот туннель.
Гибко, но на VPS появляется вход — только ключи, `fail2ban`, `GatewayPorts no`.

### Чего не делать

Не выставлять DSM (`5000/5001`) напрямую в интернет: это одна из главных целей
шифровальщиков. Если очень нужно — только reverse-proxy + 2FA + geo-фильтр.

---

## 5. Про FakeDNS и агентов (исторический контекст)

> Устарело: с 2026-12-13 FakeDNS клиентам отключён (dnsmasq → реальный DNS через туннель),
> см. §11. Ниже описано прежнее поведение.

Все имена получали синтетический адрес `198.18.0.0/15`; ratatosk по нему восстанавливал
домен и уже потом решал «direct или через выход». Отсюда:

- `.ru/.su/.рф` уходят напрямую, остальное — в туннель;
- клиенты, игнорирующие системный DNS, всё равно попадают в правила;
- DoT/DoH из LAN заблокированы правилами в `config.toml` — обойти dnsmasq не получится.

Агенты спотыкаются потому, что `198.18.0.0/15` — не глобально маршрутизируемый диапазон
(RFC 2544), и защита от SSRF считает публичный домен «внутренним адресом».
Обычно это ложное срабатывание. Точечного исключения «не подделывать этот домен»
в конфиге ratatosk 0.20.10 не видно — рабочий обход: дать агенту прокси
с разрешением имён на стороне прокси, а не отключать проверки.

---

## 6. Что осталось неизвестным

- Есть ли у провайдера публичный IPv4 (проверяется на `192.168.0.1`).
- Настройки `192.168.0.1`: DMZ, пробросы, доступ к его админке извне.
- Точный текст ошибки агента — от него зависит, нужны ли изменения в DNS вообще.

---

## 7. Не трогать без необходимости

- `/etc/ratatosk/config.toml` — full tunnel: split и DNS-блокировки убраны (остались `[inbound]`, `[routing]`, `[tun]`).
- `/etc/ratatosk/servers.txt`, `active.txt` (права `600`) — ключи VLESS; `ratatosk-failover` сам их переключает.
- Маршруты-пины выхода `94.237.118.204` через `wan` — без них failover-проба зайдёт в туннель (REALITY-линк использует тот же IP).

---

## 8. Failover: изменения от 2026-11-27

Причина «обрывов каждые 5 минут»: `link 2` (`195.60.237.42`, Reality) проходил хендшейк и
отвечал на ICMP, но **не форвардил трафик** (8/8 запросов через временный socks — таймаут).
Watchdog считал это живым резервом, переключался на него и рестартовал ratatosk, а каждый
рестарт‑цикл рвал все соединения.

Что сделано (бэкапы: `/etc/ratatosk/servers.txt.bak-20261127-043513`,
`/etc/ratatosk/exit-ips.bak-…`, `/usr/bin/ratatosk-failover.bak-…`):

| Файл | Изменение |
|---|---|
| `/etc/ratatosk/servers.txt` | мёртвый `link 2` (`195.60.237.42`) закомментирован; добавлен резерв `helsinki-finn` (`87.58.146.212`) |
| `/etc/ratatosk/exit-ips` | `94.237.118.204` + `87.58.146.212` (пины обоих выходов через WAN) |
| `/usr/bin/ratatosk-failover` | `FAIL_THRESHOLD=5`, `PROBE_TIMEOUT=4`, cooldown после переключения |

Активная конфигурация: основной `citylivecam.org` (h3/QUIC, `94.237.118.204`), резерв
`helsinki-finn` (Reality/TCP, `87.58.146.212`). Замеры резерва с самого роутера:
`example.com` 0.32 с, `github.com` 537 КБ за 0.73 с, 3 МБ — 4.4 МБ/с.

### Почему старый `link 2` (`195.60.237.42` → цепочка в NY) нерабочий

Архитектура была: RU VPS `195.60.237.42:443` (Reality) → outbound `buff-buff` →
`104.168.9.54:443` (RackNerd, NY) → интернет. Оба сервера здоровы (локально 18 МБ/с,
ICMP 0% потерь, PMTU 1472 DF проходит), но **само плечо RU↔NY режет объём** — замеры
обычным TCP `iperf3` и `nc`, без xray:

| Проверка RU→NY | Результат |
|---|---|
| TCP, 1 поток | ровно 33 304 Б, дальше стоп (воспроизводимо) |
| TCP, 5 потоков | по 33 304 Б каждый → лимит на поток |
| `iperf3` TCP | отправитель 128 КБ, получатель **0 Б** |
| `iperf3` UDP 20 Мбит/с | отправлено 19 МБ, дошло **32 КБ** (~0.2%) |
| ICMP 60 пакетов | 0% потерь |

Поэтому хендшейк и короткие ответы проходят, а всё объёмное встаёт. Прямое подключение
к NY-ноде (`104.168.9.54:443`, Reality, инбаунд «buff») работает: 1.5 МБ/с, 20 МБ за 15 с —
если резерв понадобится, лучше брать его напрямую, а не через RU-транзит.

Логика нового скрипта:

- **Один линк** — переключаться некуда: при 5 провалах подряд (≈100 с) ratatosk
  перезапускается, но не чаще одного раза в 15 минут (`SINGLE_COOLDOWN=45` тиков).
  Транзиентная просадка больше не превращается в рестарт.
- **Несколько линков** — порог 5 провалов, пауза 2 минуты после любого переключения
  (`SWITCH_COOLDOWN=6`), прежняя логика возврата на основной линк с backoff сохранена.

Проверка логики без реального вмешательства:

```sh
sed -e 's#^PROBE=.*#PROBE="https://192.0.2.1/nope"#' \
    -e 's#/etc/init.d/ratatosk restart#echo WOULD-RESTART#' \
    /usr/bin/ratatosk-failover > /tmp/fo-test.sh && chmod +x /tmp/fo-test.sh
sh /tmp/fo-test.sh &   # через ~2 мин: 5 провалов → "WOULD-RESTART"
```

Вернуть старый `link 2`, если цепочку починят: раскомментировать строку в `servers.txt`,
дописать `195.60.237.42` в `exit-ips`, `/etc/init.d/ratatosk-failover restart`.

Убрать резерв `helsinki-finn`: удалить его строку из `servers.txt` и `87.58.146.212`
из `exit-ips`, затем `/etc/init.d/ratatosk-failover restart` (при одном линке скрипт
переходит в режим «рестарт не чаще раза в 15 минут»).

## 9. Kill switch (fail-closed для WiFi, fail-open для провода)

С 2026-12-13 сеть разделена на две зоны с разной политикой при мёртвом туннеле:

| Зона | Сеть | При падении туннеля |
|---|---|---|
| `wifi` | `br-wifi` `192.168.2.0/24` | **fail-closed** — `forward_wifi`: только `→ tun0` и `→ lan`; `→ wan` → reject |
| `lan` (провод) | `br-lan` `192.168.1.0/24` | **fail-open** — `forward_lan`: `→ tun0` и `→ wan` (accept) |

Как это устроено (fw4, `nft list chain inet fw4 forward_wifi` / `forward_lan`):

- `chain forward` — `policy drop`, прыжки `br-lan → forward_lan`, `br-wifi → forward_wifi`, `wan → forward_wan`, `tun0 → forward_proxy`, иначе `handle_reject`.
- `forward_wifi`: `IPv6 → reject_to_wan`, затем `→ accept_to_proxy` (туннель), `→ accept_to_lan` (доступ к проводным, NAS), остальное — reject.
- `forward_lan`: `→ accept_to_proxy` (туннель), `→ accept_to_wan` (прямой WAN), `→ accept_to_lan`.

Когда туннель жив — маршрут по умолчанию `dev tun0`, поэтому и провод, и WiFi ходят через VPN.
Когда `tun0` исчезает — остаётся `default via 192.168.0.1 dev wan`, и дальше решает фаервол:
WiFi получает reject, провод — прямой выход.

DNS: dnsmasq отдаёт `8.8.8.8` (запросы идут через туннель). При падении туннеля запросы
dnsmasq уходят в wan (это трафик самого роутера — «провод», разрешён), но WiFi-клиенты
всё равно не могут установить соединения — их `→ wan` блокируется.

**Как проверять правильно:** с хоста в нужной зоне — WiFi-клиент (`192.168.2.x`) для
fail-closed, проводной (`192.168.1.x`) для fail-open. Хост за апстримом (`192.168.0.0/24`)
проверит не роутер, а свою сеть — на этом легко получить ложный «утечка есть».

---

## 10. Изменения от 2026-12-10

### Диагноз «интернет периодически отваливается»

Три наложившиеся причины (пример обрыва в логах: 05:10–05:13 GMT):

1. **Баг failover-скрипта.** В `servers.txt` между линками лежала закомментированная
   строка. Скрипт считает линки через `grep -v '^#'` (2), но переключается по сырому
   номеру строки `sed -n "${n}p"` — попадал в комментарий, писал его в `active.txt`,
   ratatosk падал в crash-loop (`No vless://… link found`), kill switch резал LAN на
   ~2 минуты, пока watchdog не возвращал линк 1.
2. **Резерв `helsinki-finn` (`87.58.146.212`) был недоступен с роутера:** ICMP 100%
   loss, traceroute умирал после `192.168.0.1`, REALITY-хендшейк — таймаут. С VPS тот
   же сервер был жив → похоже на бан egress-IP роутера (`5.228.112.240`, Beeline) или
   блокировку провайдером. Сервер признан нерабочим и убран из конфигурации.
3. **Основной `citylivecam` (h3/QUIC = UDP 443) периодически деградировал** на ~100 с
   (пробник 5×timeout, новые TCP-флоу `Connection timeout`) при стабильном WAN.

### Что сделано

| Файл | Изменение |
|---|---|
| `/etc/ratatosk/servers.txt` | убраны комментарии; убран `helsinki-finn`; добавлен второй линк `citylivecam-reality` (VLESS+REALITY, TCP 443) |
| `/etc/ratatosk/exit-ips` | остался только `94.237.118.204` (REALITY-линк — тот же IP) |
| `/etc/init.d/ratatosk` | запуск через `exec … 2>/dev/null` — INFO-флуд ratatosk больше не забивает `logread` (логи failover и procd остались) |
| сервер `94.237.118.204` | добавлен контейнер `xray` (VLESS+REALITY на 443/tcp, fallback → caddy); caddy снят с host-443 |

Пара линков на тот момент (основной h3, резерв REALITY — оба на `94.237.118.204`);
с 2026-12-13 порядок изменён на обратный (см. §11):

```sh
# /etc/ratatosk/servers.txt
h3://…@citylivecam.org:443?sni=citylivecam.org#citylivecam
vless://…@citylivecam.org:443?type=tcp&security=reality&pbk=…&fp=chrome&sni=citylivecam.org&sid=…&flow=xtls-rprx-vision#citylivecam-reality
```

REALITY-ключи (uuid, shortId, x25519 PrivateKey/PublicKey) — на сервере в
`/opt/ratatosk/deploy/citylivecam/xray-config.json` (chmod 600) и в ссылке выше.

### Проверка

```sh
# оба линка живы?
ratatosk --ping -f /etc/ratatosk/servers.txt   # citylivecam (tls) + citylivecam-reality (reality+vision)

# REALITY-хендшейк отдельно
ratatosk --probe -f /tmp/testlink.txt           # "REALITY handshake OK … certificate authenticated"

# какой линк активен
cut -d: -f1 /etc/ratatosk/active.txt            # h3 | vless
```

### Откат

- Убрать REALITY-линк: удалить вторую строку `servers.txt` → `count=1` (single-link).
- Вернуть лог-флуд ratatosk: в `/etc/init.d/ratatosk` вернуть `procd_set_param stderr 1`
  (бэкапы `ratatosk.bak-*`).

---

## 11. Изменения от 2026-12-13

### Цель
TCP (REALITY) основным, убрать FakeDNS, full tunnel, и разделить fail-политику:
провод — fail-open, WiFi — fail-closed.

### Что сделано

| Файл | Изменение |
|---|---|
| `/etc/ratatosk/servers.txt` | порядок: `vless://…reality` (TCP) первым, `h3://…` (UDP) вторым |
| `/etc/ratatosk/active.txt` | REALITY (TCP) активным |
| `/etc/ratatosk/config.toml` | убраны `direct_suffix` и все DNS-блокировки → full tunnel |
| `/etc/config/dhcp` | dnsmasq `list server '8.8.8.8'` вместо `198.18.0.2` (FakeDNS отключён) |
| `/etc/config/network` | добавлен `br-wifi` (`192.168.2.0/24`); WiFi-AP переведены в `network='wifi'` |
| `/etc/config/firewall` | зона `wifi` (forward REJECT) + `wifi→proxy` + `wifi→lan`; `lan→wan` (fail-open); **`masq=1` на `lan`** (WiFi→LAN виден как `192.168.1.1`) |

> **Доступ к NAS с WiFi:** DSM-фаервол NAS разрешает только `192.168.1.0/24`, а WiFi теперь
> в `192.168.2.0/24`. Поэтому добавлен masquerade на зоне `lan` — пакеты WiFi→провод выходят
> с адресом роутера `192.168.1.1`, и NAS их принимает. Минус: NAS видит все WiFi-устройства
> как `192.168.1.1`. Чистое решение — добавить `192.168.2.0/24` в DSM (`Control Panel → Security →
> Firewall → Edit Rules`) и снять masquerade (`uci delete firewall.@zone[0].masq`).

Активная пара линков (оба на `94.237.118.204`):

```sh
# /etc/ratatosk/servers.txt  (порядок = приоритет)
vless://…@citylivecam.org:443?type=tcp&security=reality&pbk=…&fp=chrome&sni=citylivecam.org&sid=…&flow=xtls-rprx-vision#citylivecam-reality
h3://…@citylivecam.org:443?sni=citylivecam.org#citylivecam
```

### Проверка

```sh
cut -d: -f1 /etc/ratatosk/active.txt                # vless (TCP) | h3 (UDP)
nslookup example.com 192.168.1.1                    # реальный IP (не 198.18.x)
nft list chain inet fw4 forward_wifi                # accept_to_proxy + accept_to_lan, reject wan
nft list chain inet fw4 forward_lan                 # accept_to_proxy + accept_to_wan
curl -fsS --interface tun0 https://ifconfig.me      # egress = 94.237.118.204
```

### Откат

Бэкапы: `/tmp/{network,wireless,dhcp,firewall}.bak-20261213-084005`.

- Вернуть FakeDNS: `uci set dhcp.@dnsmasq[0].server='198.18.0.2'` (списком), вернуть
  `direct_suffix` и блок-правила в `config.toml`, перезапустить `dnsmasq` и `ratatosk`.
- Вернуть единый kill switch: удалить зону `wifi` и forwarding `lan_wan`,
  `uci commit firewall && fw4 reload`.

### Замечание

Разделение живёт только в uci на роутере. Стандартный `install.sh` ratatosk при
переустановке вернёт «fail-closed для всего LAN» и FakeDNS — при необходимости
перенести эти настройки в `packaging/openwrt/install.sh`.

---

## 12. Изменения от 2026-12-17: двойной хоп VLESS/TLS → Хельсинки

### Цель
Ростелеком блокирует/троттлит **прямой** зарубежный трафик роутера — проверено на
REALITY, XHTTP и h3: хендшейк проходит, а данные режутся (0 Б/с). Решение — двойной хоп:
первый в РФ (трафик роутера «домашний», не блокируется), второй зарубежный (выход).
Второй хоп заодно перенесён из США (RackNerd, медленный RU→US) в Хельсинки (UpCloud,
быстрый RU→FI, ~40 мс).

### Архитектура

```
Роутер ──VLESS/TLS (ru.citylivecam.org:443)──> RUVDS ──VLESS/TLS (fi.citylivecam.org)──> Хельсинки ──> интернет
```

| Хоп | Сервер | Вход | Выход |
|---|---|---|---|
| 1 | RUVDS `194.61.234.44` | Xray VLESS/TLS `:443` (fallback → Caddy `:8080` → 302 на сайт), UUID `e70e8e18-…` | VLESS/TLS → Хельсинки `:10001` |
| 2 | Хельсинки (UpCloud) `94.237.39.248` | Xray VLESS/TLS `:10001`, UUID `32a3b73c-…` | freedom (интернет) |

### Что сделано на роутере

| Файл | Изменение |
|---|---|
| `/etc/ratatosk/servers.txt` | один линк: VLESS/TLS `:443` (адрес — IP `194.61.234.44`, `sni` — `ru.citylivecam.org`) |
| `/etc/ratatosk/exit-ips` | только `194.61.234.44` (пин выхода через WAN) |
| failover | режим одного линка — рестарт туннеля при 5 провалах, не чаще раза в 15 мин |

Активный линк:

```sh
vless://e70e8e18-…@194.61.234.44:443?type=tcp&security=tls&sni=ru.citylivecam.org&fp=chrome#ruvds-tls
```

> Адрес в линке — IP, а не домен, чтобы DNS не шёл через сам туннель (циклическая
> зависимость). `sni` остаётся доменом для TLS.
>
> **Почему VLESS/TLS на 443.** XHTTP (HTTP/2 + WebSocket-паттерн) Ростелеком
> троттлит до ~3–9 Мбит/с. VLESS/TLS на нестандартном порту 8443 сначала работал,
> но DPI научился резать и его циклически (таймауты по ~8 с). На стандартном порту
> 443 (обычный HTTPS с реальным сертификатом и `fp=chrome`) троттлинга нет — 149/149
> проб прошли, скорость ~35–50 Мбит/с. Fallback отдаёт 302 на сайт для маскировки.

Дополнительно на хопе 1 заведены два клиента для мобильных (UUID `72f0ce66-…` и
`447408f8-…`, имена `phone`/`tablet`) — те же параметры, что у линка роутера.

### Проверка

```sh
grep -o '#.*' /etc/ratatosk/active.txt                 # #ruvds-tls
curl -fsS --interface tun0 https://ifconfig.me          # egress = 94.237.39.248 (Хельсинки)
curl -s -o /dev/null -w '%{speed_download} B/s\n' --interface tun0 \
  https://speed.cloudflare.com/__down?bytes=30000000
```

Скорость ~40 Мбит/с стабильно (раньше через RackNerd ~3–44 Мбит/с со скачками).
Узкое место — первый хоп, не второй.

### Блокировка российских доменов (.ru/.рф/.su)

На первом хопе (RUVDS) включён блок российских доменов через routing + sniffing в Xray:
`.ru`, `.su`, `.рф` (xn--p1ai), `.рус` (xn--p1acf), `.moscow`, `.москва` (xn--80adxhks),
`.дети` (xn--d1acj3b), `.tatar`, `.онлайн` (xn--80asehdb), `.сайт` (xn--80aswg),
`.орг` (xn--c1avg) и `geosite:category-ru` уходят в `blackhole` — не доходят до Хельсинки.
Проверка:

```sh
curl -s -m 15 -x socks5h://127.0.0.1:1080 -o /dev/null -w '%{http_code}\n' https://ya.ru      # 000 (заблокировано)
curl -s -m 15 -x socks5h://127.0.0.1:1080 -o /dev/null -w '%{http_code}\n' https://example.com  # 200
```

Смысл: российский сайт не увидит зарубежный IP Хельсинки — трафик к нему гасится уже в РФ.
Чтобы убрать блок — удалить блок `routing.rules` с `outboundTag=block` и `blackhole`-аутбаунд
в `/opt/ratatosk/deploy/hop1/xray-config.json`.

### Серверы (инвентаризация на 2026-12-17)

| Сервер | IP | Роль | Каталог/контейнеры |
|---|---|---|---|
| RUVDS | `194.61.234.44` | хоп 1 (VLESS/TLS 443 + fallback-сайт) | `/opt/ratatosk/deploy/hop1`: `caddy` + `xray` |
| Хельсинки (UpCloud) | `94.237.39.248` | хоп 2 (VLESS/TLS, выход) | `/opt/ratatosk/deploy/hop2`: `caddy` + `xray` |
| RackNerd | `104.168.9.54` | только сайт `citylivecam.org` | `/opt/ratatosk/deploy/citylivecam`: `caddy` + `citycam` (xray/h3 удалены) |
| UpCloud Стокгольм | `212.147.244.161` | endlessdrawing.com (запасной, выключен) | очистить позже (оставить только сайт) |

### Откат
Вписать нужную строку в `servers.txt` и соответствующий IP в `exit-ips`, затем
`/etc/init.d/ratatosk-failover restart`.

## 13. Изменения от 2026-12-29: Trojan + хоп Moscow + диагноз флапов

### Цель
Ростелеком стал периодически рвать **TCP к RUVDS** (`194.61.234.44`) на обоих
протоколах (VLESS и Trojan), при живом ICMP-пинге. Проверили гипотезу «проблема в
IP RUVDS» — завели второй RU-хоп (Aeza, Москва) и переключили роутер на него.

### Диагноз (что выяснили)
- Телефон на **сотовой** связи к тому же RUVDS IP+SNI работает без ошибок →
  туннель и сервер здоровы, режется именно **домашний канал Rostelecom → RU VPS**.
- На роутере две self-inflicted причины флапов, обе починены:
  - **OOM-killer** убивал ratatosk (нет swap) → поставили **zram 208 МБ**.
  - **`max_parallel_handshakes=3`** (дефолт) → очередь хендшейков при burst-ах
    девайсов давала «Timed out waiting for a handshake slot» → подняли дефолт до **32**
    (коммит `6ed2b44` в ratatosk).
- Логи ratatosk теперь пишутся в **файл** `/var/log/ratatosk.log` (cron-ротация
  256 КБ), а не глушатся `2>/dev/null`.

### Новая архитектура (на время эксперимента)

```
Роутер ──Trojan (msk.citylivecam.org:4430)──> Moscow ──VLESS/TLS (fi.citylivecam.org)──> Хельсинки ──> интернет
        \_________________ (fallback: msk-vless, ruvds-trojan, ruvds-vless) _________________/
```

| Хоп | Сервер | Вход | Выход |
|---|---|---|---|
| 1a (primary) | Aeza Москва `45.15.186.81` | Xray **Trojan `:4430`** + **VLESS `:443`**, cert `msk.citylivecam.org` | VLESS/TLS → Хельсинки `:10001` |
| 1b (fallback) | RUVDS `194.61.234.44` | то же, cert `ru.citylivecam.org` | то же |
| 2 | Хельсинки `94.237.39.248` | Xray VLESS/TLS `:10001` | freedom |

### Что сделано на роутере

| Файл | Изменение |
|---|---|
| `/etc/ratatosk/servers.txt` | 4 линка по приоритету: `msk-trojan`, `msk-vless`, `ruvds-trojan`, `ruvds-vless` |
| `/etc/ratatosk/exit-ips` | `45.15.186.81` + `194.61.234.44` (оба пинятся /32 через WAN) |
| `/etc/ratatosk/config.toml` | добавлено `[runtime] max_connections=256`, `max_parallel_handshakes=32` |
| `/etc/init.d/ratatosk` | лог в `/var/log/ratatosk.log` (`2>>`), cron-ротация |
| `/usr/bin/ratatosk` | пересобран с Trojan (arm64-musl), бэкап `ratatosk.bak-pre-trojan` |

Активный линк (Moscow, Trojan):

```sh
trojan://<password>@45.15.186.81:4430?type=tcp&security=tls&sni=msk.citylivecam.org&fp=chrome#msk-trojan
```

> Адрес в линке — IP, SNI — домен (DNS не идёт через туннель). Trojan-пароль и UUID
> живут только на серверах и в `/etc/ratatosk/servers.txt` (mode 600), в репо — `CHANGE_ME`.

### Мобильные ключи

Заведены два клиента на хопе 1 (VLESS `:443`, по одному UUID):

| Имя | UUID (в Xray, не в репо) | Файл |
|---|---|---|
| user-1 | `1f9580e7-…` | `~/Downloads/ratatosk-keys/user-1.{txt,png}` |
| user-2 | `49ac9c9a-…` | `~/Downloads/ratatosk-keys/user-2.{txt,png}` |

Линки ведут на `msk.citylivecam.org:443` (sni тот же). QR — в `.png`.

### Эксперимент (наблюдать)

`logread | grep ratatosk-failover` на роутере:
- флапы ушли → проблема была в **IP RUVDS** (попал под ТСПУ), месяц катаемся на Moscow;
- флапы остались → ТСПУ режет паттерн «Rostelecom → RU VPS», тогда пробуем **AmneziaWG**
  (нужен arm64-модуль под ядро 6.12.112 + `awg` — в feeds нет, собирать) или перенос
  первого хопа за пределы RU.

### Откат
1. `servers.txt`: поставить нужный линк первым (или оставить 4 — failover сам откатится).
2. `exit-ips`: актуальные IP хопов.
3. `/etc/init.d/ratatosk-failover restart`.

Бэкапы: `servers.txt.bak-pre-msk`, `active.txt.bak-pre-msk`, `exit-ips.bak-pre-msk`
(на роутере). Конфиги hop1 (без секретов) — `ratatosk/deploy/hop1/`.
