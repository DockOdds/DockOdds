#!/usr/bin/env bash
set -Eeuo pipefail

image=$1
name="dockodds-smoke-$$-$RANDOM"
scratch=$(mktemp -d)
cookie="$scratch/session"
password='Synthetic smoke test password'

cleanup() {
    docker rm -f "$name" "${name}-paas" >/dev/null 2>&1 || true
    docker network rm "$name" >/dev/null 2>&1 || true
    docker volume rm "$name" "${name}-paas-vol" >/dev/null 2>&1 || true
    rm -f "$cookie" "$scratch/paas-session"
    rmdir "$scratch"
}
trap cleanup EXIT
trap 'echo "Container smoke test failed at line $LINENO" >&2' ERR

docker volume create "$name" >/dev/null
docker network create --internal "$name" >/dev/null
printf '%s\n' "$password" | docker run --rm -i --user 10001:10001 --network none -v "$name:/data" "$image" secret set app-password --stdin >/dev/null
docker run --rm -i --network none -v "$name:/data" python:3.13-alpine \
    python - < "$(dirname "$0")/seed.py"
docker run -d --name "$name" --network "$name" \
    --user 10001:10001 --read-only --cap-drop ALL --security-opt no-new-privileges \
    -e APP_LOCAL_BIND=0.0.0.0:8081 \
    -e ODDS_MONTHLY_LIMIT=0 -e ODDSPAPI_MONTHLY_LIMIT=0 -v "$name:/data" "$image" >/dev/null
address=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$name")
base="http://$address:8080"
export NO_PROXY="$address"

wait_for_app() {
    for _ in {1..30}; do
        if curl -fs "$base/healthz" >/dev/null; then return; fi
        sleep 1
    done
    echo 'DockOdds did not become ready.' >&2
    return 1
}

request() {
    curl -fsS -b "$cookie" -H 'x-matched-better: web' -H 'content-type: application/json' "$@"
}

status() {
    curl -sS -b "$cookie" -H 'x-matched-better: web' -H 'content-type: application/json' \
        -o /dev/null -w '%{http_code}' "$@"
}

login() {
    local body
    body=$(jq -n --arg password "$password" '{password: $password}')
    curl -fsS -c "$cookie" -H 'x-matched-better: web' -H 'content-type: application/json' \
        -d "$body" "$base/api/login" >/dev/null
}

wait_for_app
test "$(status "$base/api/settings")" = 401
local_base="http://$address:8081"
curl -fsS -H 'Host: 127.0.0.1:18081' "$local_base/api/session" | jq -e '.local' >/dev/null
test "$(status "$local_base/api/settings")" = 403
test "$(curl -sS -H 'Host: localhost' -X POST -o /dev/null -w '%{http_code}' "$local_base/api/logout")" = 403
[[ $(curl -fsS "$base/") == *'<title>DockOdds</title>'* ]]
[[ $(curl -fsS "$base/") != *'id="safer-gambling-bar"'* ]]
[[ $(curl -fsS "$base/") == *'id="safer-gambling-signin"'* ]]
[[ $(curl -fsS "$base/") == *'id="safer-gambling-footer"'* ]]
[[ $(curl -fsS "$base/") == *'>Odds Search</a>'* ]]
[[ $(curl -fsS "$base/") == *'https://www.gambleaware.org'* ]]
[[ $(curl -fsS "$base/") == *'https://www.taketimetothink.co.uk'* ]]
[[ $(curl -fsS "$base/") == *'https://www.gamstop.co.uk'* ]]
[[ $(curl -fsS "$base/") == *'0808 8020 133'* ]]
[[ $(curl -fsS "$base/") == *'id="nav-api-usage"'* ]]
[[ $(curl -fsS "$base/") == *'id="nav-api-toggle"'* ]]
[[ $(curl -fsS "$base/") == *'id="api-pane"'* ]]
[[ $(curl -fsS "$base/") == *'id="settings-api-usage"'* ]]
[[ $(curl -fsS "$base/") == *'id="theme-form"'* ]]
[[ $(curl -fsS "$base/") == *'id="settings-tabs"'* ]]
[[ $(curl -fsS "$base/") == *'id="match-days"'* ]]
[[ $(curl -fsS "$base/") == *'id="max-matches"'* ]]
[[ $(curl -fsS "$base/") == *'id="api-limits-form"'* ]]
[[ $(curl -fsS "$base/") != *'id="settings-log-bet"'* ]]
[[ $(curl -fsS "$base/") == *'id="task-qual-count"'* ]]
[[ $(curl -fsS "$base/") == *'id="task-free-count"'* ]]
[[ $(curl -fsS "$base/") == *'>Bet clubs</a>'* ]]
[[ $(curl -fsS "$base/") == *'id="club-form"'* ]]
[[ $(curl -fsS "$base/") == *'id="club-list"'* ]]
[[ $(curl -fsS "$base/") == *'id="club-qual-count"'* ]]
[[ $(curl -fsS "$base/") == *'id="club-free-count"'* ]]
[[ $(curl -fsS "$base/theme.css") == *'--banner-start:#16392e;'* ]]
[[ $(curl -fsS "$base/") == *'<button class="primary" id="compare">Search matches</button>'* ]]
[[ $(curl -fsS "$base/") == *'<button id="refresh" type="button">Get fresh matches</button>'* ]]
[[ $(curl -fsS "$base/") == *'id="settlement-quick"'* ]]
[[ $(curl -fsS "$base/") == *'id="match-stake-presets"'* ]]
[[ $(curl -fsS "$base/") == *'id="match-exchange"'* ]]
[[ $(curl -fsS "$base/") == *'id="bookies-exchange"'* ]]
[[ $(curl -fsS "$base/") == *'id="book-similar"'* ]]
[[ $(curl -fsS "$base/") == *'id="match-similar"'* ]]
[[ $(curl -fsS "$base/") == *'id="match-sport"'* ]]
[[ $(curl -fsS "$base/") == *'id="sports-list"'* ]]
[[ $(curl -fsS "$base/") != *'id="matched-exchange"'* ]]
[[ $(curl -fsS "$base/") != *'id="default-stake"'* ]]
[[ $(curl -fsS "$base/") == *'id="match-exchange-similar"'* ]]
[[ $(curl -fsS "$base/") == *'id="calculator-links"'* ]]
[[ $(curl -fsS "$base/") == *'id="auto-log-profit"'* ]]
[[ $(curl -fsS "$base/") == *'id="profit-strategy"'* ]]
[[ $(curl -fsS "$base/") != *'id="calculate"'* ]]
[[ $(curl -fsS "$base/") != *'id="placed"'* ]]
[[ $(curl -fsSI "$base/dockodds.png") == *'content-type: image/png'* ]]
[[ $(curl -fsSI "$base/favicon.ico") == *'content-type: image/x-icon'* ]]
[[ $(curl -fsS "$base/app.js") == *'setupMatcher'* ]]
[[ $(curl -fsS "$base/") == *'id="search-accas"'* ]]
[[ $(curl -fsS "$base/accas.js") == *'showAccas'* ]]
[[ $(curl -fsS "$base/clubs.js") == *'setupClubs'* ]]
[[ $(curl -fsS "$base/ui.js") == *'signedMoney'* ]]
[[ $(curl -fsS "$base/ledger.js") == *'applyQuickFill'* ]]
login
request "$base/api/books/directory" | jq -e '
    any(.[]; .id == "coral" and .value.category == "good")
    and any(.[]; .id == "gubbed" and .value.category == "gubbed")
    and any(.[]; .id == "prospect" and .value.category == "prospective")
' >/dev/null
request "$base/api/books" | jq -e 'all(.[]; .id != "gubbed")' >/dev/null
test "$(status -d '{"book":"gubbed","league":"soccer_epl"}' "$base/api/matches")" = 400
request -X PUT -d '{"name":"Gubbed Book","feed":"gubbed","category":"prospective"}' "$base/api/books/gubbed" >/dev/null
request "$base/api/books/directory" | jq -e 'any(.[]; .id == "gubbed" and .value.category == "prospective")' >/dev/null
request "$base/api/books/availability?league=soccer_epl" |
    jq -e '.provider == "the_odds_api" and
           ([.books[] | select(.fixtures > 0) | .book] | sort) == ["coral", "other"]' >/dev/null
request "$base/api/books/availability?league=soccer_efl_champ" |
    jq -e 'all(.books[]; .fixtures == 0)' >/dev/null
request -d '{"book":"other","league":"soccer_epl"}' "$base/api/matches" |
    jq -e '(.matches | map(.fixture.id)) == ["second"]' >/dev/null
link='{"related_to":"other","league":"soccer_epl","provider":"the_odds_api"}'
test "$(status -X PUT -d "$link" "$base/api/books/coral/link")" = 204
request "$base/api/books" | jq -e 'any(.[]; .id == "coral" and .value.related_to == "other")' >/dev/null
test "$(status -X PUT -d "$(jq '.provider = "oddspapi"' <<< "$link")" "$base/api/books/coral/link")" = 409
test "$(status -X PUT -d "$(jq '.related_to = "expired"' <<< "$link")" "$base/api/books/coral/link")" = 400
test "$(status -X PUT -d "$(jq '.related_to = "coral"' <<< "$link")" "$base/api/books/other/link")" = 400
test "$(status -X PUT -d "$(jq '.related_to = null' <<< "$link")" "$base/api/books/coral/link")" = 204
request "$base/api/tasks" | jq -e '.[0].value.offer.terms == "Back odds of at least 3.0."' >/dev/null
request -X PUT -d '{"key":"synthetic-only"}' "$base/api/settings/keys/the_odds_api" >/dev/null
request "$base/api/settings" | jq -e '.keys.the_odds_api == true and (.quota_resets_on | endswith("-01")) and (.sports | any(.id == "football" and .enabled == true)) and (.sports | any(.id == "horse_racing" and .enabled == true)) and (.api_usage | any(.provider == "the_odds_api" and .active == true and (.resets_on | endswith("-01"))))' >/dev/null
request -d '{"book":"coral","sport":"football"}' "$base/api/matches" |
    jq -e '.sport == "football" and .next_3_days == true and (.matches | any(.fixture.id == "ready" and .status == "ready"))' >/dev/null

# Stale and underfunded legs never enter the product. Unknown depth is optional.
request -d '{"book":"coral","legs":2,"stake":10,"min_leg":1.0,"max_gap":0.63}' "$base/api/accas" |
    jq -e '.fixtures == 3 and (.accas | length == 1) and .accas[0].gap == 0.63
           and (.accas[0].legs | map(.fixture.id) | sort) == ["ready","unknown"]' >/dev/null
request -d '{"book":"coral","legs":2,"stake":10,"verified_only":true}' "$base/api/accas" |
    jq -e '.fixtures == 2 and (.accas | length == 1) and .accas[0].back == 7.75
           and (.accas[0].legs | map(.fixture.id) | sort) == ["ready","short"]' >/dev/null

scope='{"task_id":"todo-1","league":"soccer_epl"}'
board=$(request -d "$scope" "$base/api/matches")
jq -e '(.matches | map(.fixture.id) | sort) == ["old", "ready"] and
        .matches[0].prices.mode == "freebet" and .matches[0].prices.stake == 10' <<< "$board" >/dev/null
test "$(status -d '{"task_id":"todo-1","book":"other","league":"soccer_epl"}' "$base/api/matches")" = 400
test "$(status -d '{"task_id":"todo-1","league":"soccer_efl_champ"}' "$base/api/matches")" = 400

pick() {
    jq -n --argjson scope "$scope" --arg id "$1" '{scope: $scope, event_id: $id, selection: "Home"}'
}

request -d "$(pick old)" "$base/api/matches/select" |
    jq -e '.status == "expired" and .prices == null' >/dev/null
match=$(request -d "$(pick ready)" "$base/api/matches/select")
jq -e '.status == "ready" and .available == 25 and .prices.back == 3.1 and (.links.back.url | startswith("https://")) and (.links.lay.url | startswith("https://"))' <<< "$match" >/dev/null
request -d '{"book":"coral","league":"soccer_epl"}' "$base/api/matches" |
    jq -e '.matches[] | select(.fixture.id == "unknown" and .status == "check_liquidity" and .prices != null and .odds_diff != null)' >/dev/null

estimate=$(request -d "$scope" "$base/api/matches/refresh")
jq -e '.cost == 1 and .spent == 0 and .remaining == null' <<< "$estimate" >/dev/null
confirmation=$(jq '{id}' <<< "$estimate")
# A just-saved snapshot fulfils the confirmation without a provider call.
request -d "$confirmation" "$base/api/matches/refresh/confirm" | jq -e '.matches | length == 2' >/dev/null
test "$(status -d "$confirmation" "$base/api/matches/refresh/confirm")" = 400

calculation=$(request -d "$(jq -c '.prices' <<< "$match")" "$base/api/calculate")
jq -e '.lay_stake > 0 and .expected_pence == (([.win, .lose] | min) * 100 | round)' <<< "$calculation" >/dev/null
request -d '{"back":1.01,"lay":3.5,"stake":1,"commission":0,"mode":"qualifying"}' "$base/api/calculate" |
    jq -e '.win == -0.72 and .lose == -0.71 and .expected_pence == -72' >/dev/null
request -X PUT -d '{"bet_retention_days":180,"auto_log_profit":false,"profit_strategy":"lesser"}' "$base/api/maintenance" >/dev/null
request "$base/api/maintenance" | jq -e '.config.bet_retention_days == 180 and .config.auto_log_profit == false and .config.profit_strategy == "lesser"' >/dev/null
bet=$(jq '{
    id:"00000000000000000000000000000001", book:"coral", task_id:"todo-1", exchange:"smarkets",
    league:"soccer_epl", fixture, event, selection, prices
}' <<< "$match")
test "$(status -d "$(jq '.book = "other"' <<< "$bet")" "$base/api/bets")" = 400
request "$base/api/tasks" | jq -e 'length == 1' >/dev/null
request -d "$bet" "$base/api/bets" | jq -e --argjson saved "$calculation" '
    .already_logged == false and .expected_pence == $saved.expected_pence
' >/dev/null
request -d "$bet" "$base/api/bets" | jq -e '.already_logged == true' >/dev/null
request "$base/api/tasks" | jq -e 'length == 0' >/dev/null
bet_url="$base/api/bets/00000000000000000000000000000001"
request "$base/api/ledger" | jq -e '.realised_pence == 200 and .compacted_count == 2 and (.open | length) == 1' >/dev/null
settlement='{"net":-2.35,"bookmaker_withdrawal":12.5,"exchange_withdrawal":4}'
test "$(status -X PUT -d '{"net":-2.35,"bookmaker_withdrawal":-1}' "$bet_url/settlement")" = 400
request -X PUT -d "$settlement" "$bet_url/settlement" >/dev/null
request -X PUT -d "$settlement" "$bet_url/settlement" >/dev/null
test "$(status -X PUT -d '{"net":0}' "$bet_url/settlement")" = 409
request "$base/api/ledger" | jq -e '
    (.open | length) == 0 and .realised_pence == -35 and .open_expected_pence == 0
    and (.recent_settled | length) == 1 and .pending_withdrawal_pence == 1650
    and .compacted_pence == 200 and .realised_count == 3
    and (.months | length) == 6 and (.months | map(.net_pence) | add) == -235
    and ([.withdrawals[].account] | sort) == ["coral", "smarkets"]
' >/dev/null
request -X PUT "$bet_url/withdrawals/bookmaker" >/dev/null
request -X PUT "$bet_url/withdrawals/bookmaker" >/dev/null
request -X PUT -d "$settlement" "$bet_url/settlement" >/dev/null
request "$base/api/ledger" | jq -e '
    .realised_pence == -35 and .pending_withdrawal_pence == 400
    and .withdrawals[0].account == "smarkets"
    and .withdrawn[0].account == "coral" and .withdrawn[0].withdrawn_at != null
' >/dev/null

docker restart "$name" >/dev/null
wait_for_app
login
request "$base/api/bets" | jq -e 'length == 1 and .[0].value.offer_id == "offer-1"' >/dev/null
request "$base/api/ledger" | jq -e '
    .realised_pence == -35 and .pending_withdrawal_pence == 400 and (.withdrawn | length) == 1
' >/dev/null
request "$base/api/settings" | jq -e '.keys.the_odds_api == true and (.quota_resets_on | endswith("-01")) and (.sports | any(.id == "football" and .enabled == true)) and (.sports | any(.id == "horse_racing" and .enabled == true)) and (.api_usage | any(.provider == "the_odds_api" and .active == true and (.resets_on | endswith("-01"))))' >/dev/null
request -d '{"book":"coral","sport":"football"}' "$base/api/matches" |
    jq -e '.sport == "football" and .next_3_days == true and (.matches | any(.fixture.id == "ready" and .status == "ready"))' >/dev/null
request -d '{"book":"coral","league":"soccer_epl"}' "$base/api/matches" |
    jq -e '.matches | any(.fixture.id == "ready" and .status == "ready")' >/dev/null
request -d '{"name":"Unlinked Book","feed":"","category":"good"}' "$base/api/books" >/dev/null
request -d '{"book":"unlinkedbook","league":"soccer_epl"}' "$base/api/matches" |
    jq -e '.feed_linked == false and ([.similar_books[].id] | sort) == ["coral", "other"]' >/dev/null
request -d '{"name":"Similar Book","feed":"","category":"good","related_to":"coral"}' "$base/api/books" >/dev/null
request -d '{"book":"similarbook","league":"soccer_epl"}' "$base/api/matches" |
    jq -e '.feed_linked == true and .mapped_from == "Coral" and (.matches | any(.fixture.id == "ready" and .status == "ready"))' >/dev/null
mapped_est=$(request -d '{"book":"similarbook","league":"soccer_epl"}' "$base/api/matches/refresh")
request -d "$(jq '{id}' <<< "$mapped_est")" "$base/api/matches/refresh/confirm" |
    jq -e '.mapped_from == "Coral" and (.matches | any(.fixture.id == "ready"))' >/dev/null
manual=$(jq '.id = "00000000000000000000000000000002" | .task_id = null | .fixture = null' <<< "$bet")
request -d "$manual" "$base/api/bets" >/dev/null
request "$base/api/ledger" | jq -e '
    .manual.open_expected_pence == .open_expected_pence
    and .overall_pence == (.realised_pence + .open_expected_pence)
    and (.months | map(.net_pence) | add) == (-235 + .open_expected_pence)
    and .manual.recent[0].realised == false
' >/dev/null
request -X PUT -d '{"net":7.25}' "$base/api/bets/00000000000000000000000000000002/settlement" >/dev/null
request "$base/api/ledger" | jq -e '
    .manual.realised_pence == 725 and .manual.open_expected_pence == 0
    and .overall_pence == 690 and .manual.recent[0].realised
' >/dev/null
request -X PUT -d '{"bet_retention_days":180,"auto_log_profit":true,"profit_strategy":"fifty_fifty"}' "$base/api/maintenance" >/dev/null
request -d '{"id":"00000000000000000000000000000003","book":"coral","event":"Auto Test","selection":"Home","exchange":"smarkets","league":"soccer_epl","prices":{"back":4.0,"lay":4.2,"stake":10.0,"commission":0.0,"mode":"qualifying"}}' "$base/api/bets" |
    jq -e '.auto_settled == true and .expected_pence == -47' >/dev/null
request "$base/api/ledger" | jq -e '(.open | length) == 0 and .realised_pence == 643' >/dev/null
request -d '{"id":"00000000000000000000000000000004","exchange":"smarkets","prices":{"back":4.0,"lay":4.2,"stake":10.0,"commission":0.0,"mode":"qualifying"}}' "$base/api/bets" |
    jq -e '.auto_settled == true and .expected_pence == -47' >/dev/null
request "$base/api/ledger" | jq -e '.realised_pence == 596' >/dev/null
request -X PUT -d '{"matched_exchange":"betfair_ex_uk"}' "$base/api/settings/matched-exchange" >/dev/null
request "$base/api/settings" | jq -e '.value.matched_exchange == "betfair_ex_uk"' >/dev/null
request -X PUT -d '{"matched_exchange":null}' "$base/api/settings/matched-exchange" >/dev/null
request -X PUT -d '{"banner_start":"#0f2e4d","banner_end":"#0a1f36","banner_angle":135,"accent":"#1565c0","background":"#f1f5f9","usage_high":"#0ea5e9","usage_mid":"#f59e0b","usage_low":"#ef4444","usage_warn_pct":25,"usage_smooth":true}' "$base/api/settings/theme" >/dev/null
[[ $(curl -fsS "$base/theme.css") == *'--banner-start:#0f2e4d;'* ]]
request -X POST "$base/api/settings/theme/reset" >/dev/null
[[ $(curl -fsS "$base/theme.css") == *'--banner-start:#16392e;'* ]]
batch_tasks=$(request -d '{"book":"coral","title":"Offer batch","qualifying_count":1,"qualifying_stake":10,"free_count":2,"free_stake":5}' "$base/api/tasks/batch")
jq -e 'length == 3 and .[0].value.mode == "qualifying" and .[1].value.mode == "freebet" and .[2].value.mode == "freebet"' <<< "$batch_tasks" >/dev/null
for tid in $(jq -r '.[].id' <<< "$batch_tasks"); do
    request -X DELETE "$base/api/tasks/$tid" >/dev/null
done

# A qualifying double and a single free bet can share an offer. Both the
# search and the log must enforce the saved double, even on a forged request.
manual_before=$(request "$base/api/ledger" | jq '.manual.realised_pence')
acca_batch='{"book":"coral","title":"Weekend acca","qualifying_count":1,"qualifying_stake":10,"free_count":1,"free_stake":5,"qualifying_acca":{"legs":2,"max_gap":2.49,"min_combined":7.75,"verified_only":true},"plan":{"league":"soccer_epl"}}'
test "$(status -d "$(jq '.free_acca = {legs:7}' <<< "$acca_batch")" "$base/api/tasks/batch")" = 400
request "$base/api/tasks" | jq -e 'length == 0' >/dev/null
mixed=$(request -d "$acca_batch" "$base/api/tasks/batch")
jq -e '.[0].value.format == "accumulator" and .[1].value.format == "single"' <<< "$mixed" >/dev/null
acca_scope=$(jq '.[0] | .value.acca + {task_id:.id,book:.value.book,stake:.value.stake}' <<< "$mixed")
test "$(status -d "$acca_scope" "$base/api/matches")" = 400
test "$(status -d "$(jq '.max_gap = null' <<< "$acca_scope")" "$base/api/accas")" = 400
test "$(status -d "$(jq '.book = "other"' <<< "$acca_scope")" "$base/api/accas")" = 400
test "$(status -d "$(jq '.stake = 1' <<< "$acca_scope")" "$base/api/accas")" = 400
acca=$(request -d "$acca_scope" "$base/api/accas" | jq -e '.accas[0]')
acca_log=$(jq --argjson scope "$acca_scope" '{id:"00000000000000000000000000000005",scope:$scope,legs:.legs,exchange:"smarkets"}' <<< "$acca")
test "$(status -d "$(jq '.legs[0].back = 4' <<< "$acca_log")" "$base/api/bets/acca")" = 409
request "$base/api/tasks" | jq -e 'length == 2' >/dev/null
request -d "$acca_log" "$base/api/bets/acca" |
    jq -e '.already_logged == false and .expected_pence == null and .auto_settled == false' >/dev/null
request -d "$acca_log" "$base/api/bets/acca" | jq -e '.already_logged == true' >/dev/null
request "$base/api/tasks" | jq -e 'length == 1 and .[0].value.mode == "freebet"' >/dev/null
request "$base/api/ledger" | jq -e '(.open | length) == 1 and .open[0].value.acca.stake_pence == 1000
    and .open[0].value.acca.back == 7.75 and (.open[0].value.acca.legs | length) == 2' >/dev/null
request -X PUT -d '{"net":-0.50}' "$base/api/bets/00000000000000000000000000000005/settlement" >/dev/null
request "$base/api/ledger" | jq -e --argjson previous "$manual_before" \
    '.realised_pence == 546 and .manual.realised_pence == $previous' >/dev/null
request -X DELETE "$base/api/tasks/$(jq -r '.[1].id' <<< "$mixed")" >/dev/null

# A single qualifier can also unlock a stake-returned free acca.
reward_batch=$(jq '.free_acca = .qualifying_acca | del(.qualifying_acca) | .plan.free_stake_returned = true' <<< "$acca_batch")
rewards=$(request -d "$reward_batch" "$base/api/tasks/batch")
single=$(jq '.[0] | {task_id:.id,book:.value.book}' <<< "$rewards")
request -d "$single" "$base/api/matches" | jq -e '.matches | length > 0' >/dev/null
reward_scope=$(jq '.[1] | .value.acca + {task_id:.id,book:.value.book,stake:.value.stake}' <<< "$rewards")
reward=$(request -d "$reward_scope" "$base/api/accas" | jq -e '.accas[0]')
reward_log=$(jq --argjson scope "$reward_scope" '{id:"00000000000000000000000000000006",scope:$scope,legs:.legs,exchange:"smarkets"}' <<< "$reward")
request -d "$reward_log" "$base/api/bets/acca" | jq -e '.auto_settled == false' >/dev/null
request "$base/api/ledger" | jq -e '.open[0].value | .mode == "freebet" and .acca.stake_pence == 500 and .acca.stake_returned' >/dev/null
request "$base/api/tasks" | jq -e 'length == 1 and .[0].value.format == "single"' >/dev/null
request -X DELETE "$base/api/tasks/$(jq -r '.[0].id' <<< "$rewards")" >/dev/null

club=$(request -d '{"book":"coral","title":"Coral Club","qualifying":2,"qualifying_stake":5,"free":1,"free_stake":5}' "$base/api/clubs")
club_id=$(jq -er '.id' <<< "$club")
request -X POST "$base/api/clubs/$club_id/run" | jq -e '.added == 3 and .already_queued == false' >/dev/null
request -X POST "$base/api/clubs/$club_id/run" | jq -e '.added == 0 and .already_queued == true' >/dev/null
request "$base/api/clubs" | jq -e --arg id "$club_id" 'any(.clubs[]; .id == $id and .queued_this_week == true and .open_qualifying == 2 and .open_free == 1)' >/dev/null
request -X DELETE "$base/api/clubs/$club_id" >/dev/null
docker exec "$name" /usr/local/bin/dockodds secret unset app-password >/dev/null
docker restart "$name" >/dev/null
wait_for_app
test "$(status "$base/api/settings")" = 401
curl -fsS -H 'Host: localhost' "$local_base/api/settings" | jq -e '.value' >/dev/null

# Verify zero-config PaaS first-run browser setup (simulating Railway root-mounted /data volume, dropping to UID 10001).
paas_name="${name}-paas"
paas_vol="${name}-paas-vol"
paas_cookie="$scratch/paas-session"
paas_password='Synthetic PaaS setup password'
docker volume create "$paas_vol" >/dev/null
docker run --rm --network none -v "$paas_vol:/data" debian:bookworm-slim sh -c 'chown 0:0 /data && chmod 0755 /data' >/dev/null
docker run -d --name "$paas_name" --network "$name" \
    --read-only --security-opt no-new-privileges \
    -e PORT=9090 -e APP_SECURE_COOKIE=false \
    -v "$paas_vol:/data" "$image" >/dev/null
paas_addr=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$paas_name")
paas_base="http://$paas_addr:9090"
export NO_PROXY="$address,$paas_addr"
paas_ready=0
for _ in {1..30}; do
    if curl -fs "$paas_base/healthz" >/dev/null; then
        paas_ready=1
        break
    fi
    sleep 1
done
test "$paas_ready" = 1
curl -fsS "$paas_base/api/setup/status" | jq -e '.setup_required == true and .username_required == false' >/dev/null
paas_setup=$(jq -n --arg password "$paas_password" '{username: "alex", password: $password, currency: "EUR", exchange: "betfair_ex_uk", commission: 5, provider: "manual", auto_log_profit: true}')
curl -fsS -c "$paas_cookie" -H 'x-matched-better: web' -H 'content-type: application/json' \
    -d "$paas_setup" "$paas_base/api/setup" >/dev/null
curl -fsS "$paas_base/api/setup/status" | jq -e '.setup_required == false and .username_required == true' >/dev/null
test "$(curl -sS -H 'x-matched-better: web' -H 'content-type: application/json' -d "$paas_setup" -o /dev/null -w '%{http_code}' "$paas_base/api/setup")" = 403
curl -fsS -b "$paas_cookie" "$paas_base/api/settings" | jq -e '.value.currency == "EUR" and .value.exchange == "betfair_ex_uk"' >/dev/null
docker rm -f "$paas_name" >/dev/null
docker volume rm "$paas_vol" >/dev/null
rm -f "$paas_cookie"

echo 'Container smoke test passed.'
