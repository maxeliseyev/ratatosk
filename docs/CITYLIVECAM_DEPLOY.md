# Развёртывание citylivecam + h3-транспорт на VPS

Наш сервер: сайт с живой городской камерой (`citycam`) и h3-транспорт
(`vproxy-server`) делят порт **443**. Caddy отдаёт сайт по TCP 443, транспорт
занимает UDP 443 и неавторизованным клиентам (браузер, активный пробинг) отдаёт
тот же сайт. Снаружи обе стороны 443 выглядят одинаково.

Этот runbook — только специфичная для нас часть. Базовую подготовку VPS
(пользователь, SSH по ключу, Docker, fail2ban, unattended-upgrades) сделай по
`NEW_VPS_SETUP.md`, затем продолжай отсюда.

---

## 0. Выбор сервера (до аренды)

- **Регион:** Финляндия (ближе всего к Москве, ~20–40 мс), затем Нидерланды/
  Германия.
- **Хостер:** небольшой европейский со своей AS. Избегать крупных, популярных у
  VPN-сервисов, — ТСПУ учитывает репутацию AS.
- **Тариф:** 1 vCPU / 1 ГБ RAM (образы готовые, на сервере ничего не
  компилируется), от 2 ТБ трафика, **IPv6**, помесячная оплата.
- **Пробный день:** первые сутки почасово, прогнать `scripts/tspu-trial.sh` из
  репозитория vproxy с Теле2 и с проводной сети. QUIC проходит без заморозок —
  оставляем, нет — удаляем и берём следующего.

---

## 1. Проверка репутации (до запуска)

Домен `citylivecam.org` уже куплен, но перед запуском проверь ещё раз — и
обязательно **IP сервера** после аренды:

- **Реестр РКН** — не заблокированы ли домен и IP.
- **Spamhaus DBL** (домен) и **Spamhaus ZEN** (IP).
- **Wayback Machine** — нет ли чужого прошлого у IP.

IP в чёрных списках — повод сменить сервер, а не запускаться на нём.

---

## 2. DNS

На домене `citylivecam.org`:

- `A` → IPv4 сервера, `AAAA` → IPv6 сервера.
- Записи **напрямую на сервер, без прокси Cloudflare** (серый, не оранжевый
  облачок): транспорту нужен настоящий UDP до сервера, прокси его съест.

Проверка:

```bash
dig +short A citylivecam.org
dig +short AAAA citylivecam.org
```

---

## 3. Firewall: добавить UDP 443

Базовый гайд открывает только `443/tcp`. Нам нужен и UDP:

```bash
sudo ufw allow 443/udp
sudo ufw status verbose     # должны быть 22, 80/tcp, 443/tcp, 443/udp
```

Порт 80/tcp нужен Caddy для выпуска сертификата Let's Encrypt — он уже открыт.

---

## 4. Клонирование репозитория (приватный)

`github.com/maxeliseyev/citylivecam` приватный. На сервере — доступ только на
чтение, через deploy-key:

```bash
ssh-keygen -t ed25519 -f ~/.ssh/citylivecam_deploy -N ''
cat ~/.ssh/citylivecam_deploy.pub
# → добавить этот ключ в GitHub: репозиторий citylivecam →
#   Settings → Deploy keys → Add deploy key (read-only, без write)

GIT_SSH_COMMAND='ssh -i ~/.ssh/citylivecam_deploy' \
  git clone git@github.com:maxeliseyev/citylivecam.git
cd citylivecam
```

---

## 5. Конфигурация

```bash
cp .env.example .env
nano .env
```

Проставить:

```ini
DOMAIN=citylivecam.org
CITYCAM_UPSTREAM=https://publicstreamer1.cotrip.org:443/rtplive/025S22410CAM1RHS/playlist.m3u8
VPROXY_VERSION=0.18.0
CITYCAM_VERSION=latest
```

`VPROXY_VERSION` — конкретный релиз vproxy-server с поддержкой `site_backend`
(≥ 0.18.0), не `latest`.

Сгенерировать конфиг транспорта (создаст `server.toml` и одноразовый
`.h3-uuid`, оба вне git):

```bash
bash setup.sh
```

Скрипт напечатает клиентскую ссылку `h3://…@citylivecam.org:443?sni=…` —
сохрани её, добавишь в подписку.

Индивидуальные ссылки (по одной на человека) — через `accounts.sh`:

```bash
bash accounts.sh add alice    # новый аккаунт, печатает h3://…#alice
bash accounts.sh list         # все аккаунты со ссылками
bash accounts.sh rm alice     # удалить
docker compose restart vproxy-server   # применить add/rm
```

Файл `accounts.tsv` (имя→uuid) приватный и в git не идёт — держи бэкап.

---

## 6. Запуск (по шагам, чтобы получить сертификат)

Все три сервиса идут **готовыми образами** (CI собирает citycam в ghcr), на
сервере ничего не компилируется.

```bash
# 0. Скачать готовые образы
docker compose pull
#   Репозиторий приватный → образ citycam приватный. Либо сделать пакет
#   citycam публичным (GitHub → репозиторий → Packages), либо на VPS:
#   docker login ghcr.io -u <user>  (PAT со scope read:packages)

# 1. Сначала сайт и Caddy — Caddy выпускает сертификат
docker compose up -d caddy citycam

# 2. Дождаться сертификата (одна-две минуты)
docker compose logs -f caddy | grep -i "certificate obtained"
#   Ctrl+C, как увидишь строку про сертификат

# 3. Поднять транспорт на 443/udp (он читает сертификат из тома Caddy)
docker compose up -d
docker compose ps        # все три сервиса up
```

Если `vproxy-server` перезапускается — сертификат ещё не готов; подожди и
посмотри `docker compose logs vproxy-server`.

---

## 7. Проверка

```bash
# Сайт по TCP 443 (HTTP/2) — должен быть 200
curl -sI --http2 https://citylivecam.org/ | head -1

# Плейлист камеры проксируется
curl -s https://citylivecam.org/stream/playlist.m3u8 | head -1   # #EXTM3U

# HTTP/3 на UDP 443 отвечает тем же сайтом (с машины с curl --http3)
curl -sI --http3-only https://citylivecam.org/ | head -1

# Открыть https://citylivecam.org в браузере — играет живая камера
```

С телефона: добавить ссылку `h3://…` из `setup.sh` в подписку/клиент и
проверить соединение. Прогнать `scripts/tspu-trial.sh` с Теле2.

---

## 8. Эксплуатация

- **Обновление транспорта** после нового релиза vproxy:
  ```bash
  nano .env                       # VPROXY_VERSION=0.XX.0
  docker compose pull vproxy-server
  docker compose up -d vproxy-server
  ```
- **Обновление сайта citycam** после пуша в main (CI собрал новый образ):
  ```bash
  docker compose pull citycam && docker compose up -d citycam
  ```
- **Сменить камеру:** поправить `CITYCAM_UPSTREAM` в `.env`, затем
  `docker compose up -d citycam`.
- **Логи:** `docker compose logs -f vproxy-server` / `caddy` / `citycam`.
- **Мониторинг:** внешний (UptimeRobot) на `https://citylivecam.org/` — проверка,
  что сайт жив; заодно это обычный трафик к сайту.
- **Бэкап:** сохрани вне сервера `.env`, `accounts.tsv`, `server.toml` — в них
  домен и uuid аккаунта. Потеряешь `.h3-uuid` — сменится клиентская ссылка.
- **Запасной сервер:** существующий REALITY-сервер; подписка раздаёт оба, смена
  сервера без перенастройки телефонов.

---

## Чек-лист

| Задача | Готово |
|--------|--------|
| База по `NEW_VPS_SETUP.md` пройдена | ☐ |
| Регион/хостер выбран, IPv6 есть | ☐ |
| Домен и IP проверены (РКН, Spamhaus, Wayback) | ☐ |
| A/AAAA на сервер, без прокси Cloudflare | ☐ |
| UFW открыл 443/udp (вдобавок к 443/tcp и 80/tcp) | ☐ |
| Репозиторий склонирован по deploy-key | ☐ |
| `.env` заполнен, `VPROXY_VERSION` закреплён | ☐ |
| `setup.sh` отработал, ссылка сохранена | ☐ |
| Caddy получил сертификат | ☐ |
| Все три сервиса up | ☐ |
| Сайт по TCP и HTTP/3, камера играет | ☐ |
| Транспорт проверен с телефона (Теле2) | ☐ |
| Мониторинг и бэкап настроены | ☐ |
