# hop1 — первый хоп (RU), Xray Trojan + VLESS + блокировка RU

Первый хоп цепочки: роутер/клиенты → **hop1 (RU)** → hop2 (Хельсинки) → интернет.
Трафик к hop1 идёт из РФ как «домашний», поэтому не режется Ростелекомом так, как
прямой зарубежный.

## Что внутри

| Файл | Назначение |
|---|---|
| `xray-config.json` | Xray: **Trojan `:4430`** + **VLESS `:443`**, fallback → Caddy `:8080`; аутбаунды `helsinki` (VLESS/TLS → hop2) и `block` (blackhole); routing блокирует `.ru`/`.su`/`.рф`/… и `geosite:category-ru` |
| `Caddyfile` | Let's Encrypt на `:8443`, сайт-заглушка `:8080` → 302 на городской сайт |
| `docker-compose.yml` | контейнеры `xray` (443+4430) и `caddy` (80+8443), общий volume с сертификатами |

## Секреты — НЕ коммитятся

В `xray-config.json` все UUID заменены на `00000000-…`, Trojan-пароль на `CHANGE_ME`.
Перед деплоем подставь реальные значения:

- VLESS `clients[].id` — по одному UUID на клиента (роутер, phone, tablet, user-1, user-2, …).
- Trojan `clients[].password` — общий пароль (или по одному на клиента).
- Аутбаунд `helsinki` → `users[].id` — UUID hop2.

## Две инстанции (различаются только доменом/сертификатом)

| Инстанция | IP | Домен (SNI + cert) | Каталог на сервере |
|---|---|---|---|
| RUVDS | `194.61.234.44` | `ru.citylivecam.org` | `/opt/ratatosk/deploy/hop1` |
| Aeza Москва | `45.15.186.81` | `msk.citylivecam.org` | `/opt/ratatosk/deploy/hop1` |

Разница — только `DOMAIN` в `docker-compose.yml`, сайт в `Caddyfile` и пути сертификата
в `xray-config.json` (Caddy кладёт их в `/data/caddy/certificates/.../<домен>/`).

## Деплой

```sh
# 1) поправить домен + секреты
# 2) на сервере:
sudo mkdir -p /opt/ratatosk/deploy/hop1
# скопировать 3 файла в /opt/ratatosk/deploy/hop1/
cd /opt/ratatosk/deploy/hop1
sudo docker compose up -d
```

Caddy сам выпустит сертификат (нужен A-record домена на IP сервера и порт 80).
Проверка: `curl -sk -o /dev/null -w '%{http_code}\n' --resolve <домен>:443:<IP> https://<домен>/` → `302`.

## Блокировка RU

`routing.rules` с `outboundTag=block` (плюс `sniffing` http/tls/quic) гасит `.ru`, `.su`,
`.рф` (xn--p1ai), `.рус` (xn--p1acf), `.moscow`, `.москва` (xn--80adxhks),
`.дети` (xn--d1acj3b), `.tatar`, `.онлайн` (xn--80asehdb), `.сайт` (xn--80aswg),
`.орг` (xn--c1avg) и `geosite:category-ru` уже на hop1 — до hop2 они не доходят.
Чтобы отключить — удалить правило и аутбаунд `block`.
