# Check model charges for an agent

Use **Dashboard → Add widget → Model spend** to compare a closed period
of Model Router requests with an independent billing export. Each source
has its own period and coverage. Manager keeps amounts separate because
two sources can describe the same requests.

## Prepare the two inputs

Use Python 3.11 or later on the machine with access to the records. Keep
both inputs in a private directory outside the web server.

1. Save the Router's JSON lines from standard output for the entire period.
   Include every rotated file that overlaps the period. Use a dedicated
   Router or a credential class used exclusively by this agent. A class
   shared by several agents cannot establish ownership.
2. Export the charges for exactly those final requests. Use an authorized
   billing record that correlates each provider charge with the Router's
   response `x-request-id`. A provider's own request ID can differ. If
   you cannot establish this mapping, leave the receipt missing. Combine
   any billable retries into a single amount per Router request.

Write one JSON object per line with exactly these fields. This example
represents $0.003500 for one request.

```json
{"agent":"atlas","request_id":"1234567890abcdef1234567890abcdef","cost_microusd":3500}
```

Amounts are integer millionths of a US dollar from 0 through 10¹². Include
zero only for a confirmed free request. Keep estimates, refunds, credits,
tax and subscription fees separate. The exporter makes no calls to a
billing service.

## Publish a private snapshot

Replace the dates, paths and class with your own. The period includes
the start and excludes the end, using the Router's final event timestamp.
Use `--dedicated` in place of `--class batch` if every request belongs to
this agent. Repeat `--audit` or `--receipts` for more files.

```sh
reports="$HOME/.local/state/manager-reports"
mkdir -p -m 700 "$reports"
python3 -B scripts/widgets/billing_report.py atlas "$reports/spend.json" \
  --audit "$HOME/billing/router.jsonl" --receipts "$HOME/billing/charges.jsonl" \
  --since 2025-01-01T00:00:00Z --until 2025-01-02T00:00:00Z \
  --class batch --interval 30
```

The command rechecks the same period every 30 seconds. Omit `--interval`
for one snapshot. Each input set can contain up to 250,000 lines and
128 MiB with a 64 KiB line limit. Identical records count once. Conflicting
records, malformed receipts or a different agent stop publication. An
existing snapshot expires after two minutes.

Add this source to the [widget adapter configuration](widgets.md).
Substitute the absolute output path and your enrolled IDs.

```json
{
  "id": "spend", "node": "east", "resource": "router", "agent": "atlas",
  "kind": "report", "view": "billing",
  "path": "/home/atlas/.local/state/manager-reports/spend.json"
}
```

Restart the adapter and add **Model spend** to the selected dashboard.
**Reconciled spend** appears only when every observed final request has
a receipt and every receipt matches. With incomplete coverage, compare
**Matched charges** with the missing and unmatched counts. Cancelled
and failed requests may still incur charges. Token samples count requests
with reported usage. Check for gaps in both exports before trusting any
total. Missing records on both sides cannot be detected by matching.

To publish from a separate host, use the [mutual TLS example](report-sharing.md).
Only the aggregate snapshot needs to leave the billing host.
