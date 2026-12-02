// Test asof joins against original elle artifact

// Trade data: sym, time, price
trade_sym: `AAPL`AAPL`AAPL`GOOG`GOOG`GOOG;
trade_time: 09:30:00.000 09:30:01.000 09:30:03.000 09:30:00.000 09:30:02.000 09:30:04.000;
trade_price: 150.0 150.5 151.0 2800.0 2801.0 2802.0;
trade_size: 100 200 150 50 75 100;

// Quote data: sym, time, bid, ask
quote_sym: `AAPL`AAPL`AAPL`AAPL`GOOG`GOOG`GOOG`GOOG;
quote_time: 09:30:00.000 09:30:00.500 09:30:02.000 09:30:02.500 09:30:00.000 09:30:01.000 09:30:03.000 09:30:03.500;
quote_bid: 149.9 150.0 150.4 150.5 2799.0 2800.0 2801.0 2801.5;
quote_ask: 150.1 150.2 150.6 150.7 2800.5 2800.6 2801.5 2801.6;

// asof join: trade asof quote (get latest quote at or before trade time)
// aj[`sym`time; trade; quote]
// In q: select from trade aj `sym`time!(`sym`time; quote)
// Actually: aj[`sym`time; ([] sym: trade_sym; time: trade_time); ([] sym: quote_sym; time: quote_time; bid: quote_bid; ask: quote_ask)]

t: ([] sym: trade_sym; time: trade_time; price: trade_price; size: trade_size);
q: ([] sym: quote_sym; time: quote_time; bid: quote_bid; ask: quote_ask);

// Test aj - asof join
result: aj[`sym`time; t; q];
"=== aj result ===";
result;

// Test aj0 - asof join without filling
result0: aj0[`sym`time; t; q];
"=== aj0 result ===";
result0;

// Test ajf - asof join with fill
resultf: ajf[`sym`time; t; q];
"=== ajf result ===";
resultf;

// Test ajf0 - asof join without fill
resultf0: ajf0[`sym`time; t; q];
"=== ajf0 result ===";
resultf0;

// Test wj - window join
resultw: wj[-1000 1000; `sym`time; t; ([] sym: quote_sym; time: quote_time; bid: quote_bid; ask: quote_ask)];
"=== wj result ===";
resultw;

// Test lj - left join
resultl: lj[`sym`time; t; q];
"=== lj result ===";
resultl;

exit 0
