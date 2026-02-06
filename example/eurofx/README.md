# Euro FX Historical Rates

Pipeline that downloads ECB Euro foreign exchange reference rates and runs three parallel filter steps on the data.

**Data source:** <https://csvbase.com/table-munger/eurofxref-hist>

## DAG

```mermaid
flowchart TD
    accTitle: Pipeline DAG
    download[download]
    filter_majors[filter_majors]
    monthly_avg[monthly_avg]
    extremes[extremes]
    summary[summary]
    download --> filter_majors
    download --> monthly_avg
    download --> extremes
    extremes --> summary
    filter_majors --> summary
    monthly_avg --> summary
```

## Steps

| Step            | Description                                                      |
| --------------- | ---------------------------------------------------------------- |
| `download`      | Fetch the full CSV (~267k rows, 41 currencies, 1999–present)     |
| `filter_majors` | Extract USD/GBP/JPY/CHF rows from the last 5 years               |
| `monthly_avg`   | Compute monthly average rates per currency for 2024              |
| `extremes`      | Find min/max rate and date range per currency across all history |
| `summary`       | Combine the three filter outputs into a text report              |

The three filter steps are independent and run in parallel.

## Usage

```sh
rvc run
rvc status
rvc metrics
```
