// TAQ Bar Generation using elle q-dialect
// Functional approach using q-SQL select by (no while loops)

// --- Trade data (columnar): sym, time_ms, price, size ---
syms: `AAPL`AAPL`AAPL`AAPL`AAPL`AAPL`GOOG`GOOG`GOOG`GOOG`GOOG`MSFT`MSFT`MSFT`MSFT;
times: 3600000 3600500 3601200 3601800 3602500 3603000 3600000 3600500 3601200 3601800 3602500 3600000 3600500 3601200 3601800;
prices: 150.10 150.25 149.90 150.30 150.15 150.40 2800.00 2801.50 2799.00 2802.00 2800.50 300.00 300.50 299.80 300.20;
sizes: 100 200 150 300 250 100 50 75 60 80 90 400 350 300 450;

// --- TAQ bar generator using q-SQL select by ---
interval: 60000;                                    // 1-minute bars
bucket: times div interval * interval;              // floor to bar boundary
t: ([] sym: syms; time: bucket; price: prices; size: sizes);

// Aggregate OHLCV by (sym, time)
bars: select open:first price, high:max price, low:min price, close:last price, vol:sum size by sym, time from t;

bars

exit 0
