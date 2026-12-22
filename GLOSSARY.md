# Quant Trellis

Quant Trellis lets researchers compare trading strategies on the same market history and trace each change in a portfolio back to its cause. This glossary covers offline BTC/USDT spot research.

## Language

### Research

**Experiment**:
A research question together with the strategies, market history, funding schedule and trading assumptions chosen to answer it.

**Backtest**:
A historical simulation of one or more strategies under the conditions of an **Experiment**.

**Backtest period**:
The span of market history a **Backtest** covers, from the opening of its first **Candle** up to but excluding the closing time of its last.
_Avoid_: Date range, window

**Trace**:
The ordered record of events in a **Backtest**, linking market observations to decisions and financial events to changes in **Positions**.

**Strategy**:
A rule for choosing whether and how much to buy or sell, or whether to hold.

**Strategy version**:
The label an author assigns to a revision of a **Strategy**. Two revisions can share a label, so matching versions alone do not establish that two **Backtests** used identical strategy code.

### Assets and trading pairs

**Asset**:
Something of value that a **Portfolio** can hold or trade, such as BTC or USDT.

**Trading pair**:
Two **Assets** traded against each other, with the **Base asset** listed first and the **Quote asset** second. A price of 90,000 for BTC/USDT means one BTC costs 90,000 USDT.

**Base asset**:
The first **Asset** in a **Trading pair**, whose quantity is bought or sold. In BTC/USDT, the **Base asset** is BTC.

**Quote asset**:
The **Asset** used to price one unit of the **Base asset** in a **Trading pair**. In BTC/USDT, the **Quote asset** is USDT.

### Market observations

**Candle**:
A summary of trading in a **Trading pair** over one interval. It records the opening, high, low and closing prices and the volume traded in units of the **Base asset**.

**Candle close**:
The point when a **Candle** is complete and its full contents are available for a **Decision**.

**Next open**:
The opening of the next **Candle** after a **Decision**. It can share a timestamp with the preceding **Candle close** while offering a different price.

**Price drawdown**:
The percentage decline in a **Trading pair**’s closing price from its highest closing price so far. The built-in drawdown **Strategy** uses this measure to time purchases.
_Avoid_: Portfolio drawdown

### Decisions and execution

**Decision**:
A **Strategy**’s choice to buy, sell or hold at a **Candle close**, together with its reason.

**Hold**:
A **Decision** that creates no **Order**.
_Avoid_: Unfilled order

**Order**:
A request to buy or sell the **Base asset** at the **Next open**, arising from a **Decision**. A buy specifies the **Requested notional** in the **Quote asset** and a sell specifies a quantity of the **Base asset**.

**Requested notional**:
The amount of the **Quote asset** a **Strategy** requests to spend on a buy before fees. Rounding down the quantity of the **Base asset** can make the **Gross notional** smaller than the requested amount.
_Avoid_: Total cost

**Fill**:
The execution of an **Order** at a specific price for a specific quantity of the **Base asset**.

**Rejection**:
The outcome of an **Order** attempted at the **Next open** with insufficient funds or a quantity or value that rounds to zero. An estimated **Fee** on a **Rejection** is never charged.

**Unfilled order**:
An **Order** for which the **Backtest** ends before the **Next open**, so no execution attempt occurs.
_Avoid_: Rejected order

### Portfolio accounting

**Portfolio**:
The collection of **Positions** tracked independently for one **Strategy** in a **Backtest**. Strategies under comparison each receive the full deposit schedule.

**Deposit**:
An external contribution of an **Asset** to a **Portfolio**. In a BTC/USDT **Backtest**, each **Deposit** increases the USDT **Position**.

**Valuation currency**:
The common unit in which a **Portfolio** reports **Position values** and **Equity**. In a BTC/USDT **Backtest**, USDT serves as both the **Quote asset** and the **Valuation currency**.

**Position**:
The quantity of one **Asset** held in a **Portfolio**. In a BTC/USDT **Backtest**, BTC and USDT are separate **Positions**.

**Position value**:
The quantity held in a **Position** multiplied by its unit price in the **Valuation currency**. When USDT is the **Valuation currency**, a **Position** of 500 USDT has a value of 500 USDT.

**Gross notional**:
The pre-fee value of an **Order** in the **Quote asset**, calculated by multiplying the quantity of the **Base asset** by the price at the **Next open**. It applies to both a **Fill** and a **Rejection**.

**Fee**:
A charge in the **Quote asset** calculated from the **Gross notional** of a **Fill**. It increases the cost of a purchase or reduces the proceeds of a sale.

**Ledger entry**:
A signed change in the quantity of one **Position**, attributable to a **Deposit**, **Fill** or **Fee**.

**Ledger**:
The complete record of **Ledger entries** for a **Portfolio**. Summing the entries by **Asset** gives the quantity of each **Position**.

**Equity**:
The net value of a **Portfolio**, expressed in its **Valuation currency**. In a BTC/USDT spot **Backtest**, final equity is the sum of both **Position values**, with BTC valued at the last closing price.
_Avoid_: Profit

### Performance

**Time-weighted return**:
The compounded growth of a **Portfolio** across **Candles**, with the effect of **Deposits** removed. Every **Candle** counts equally, however little the **Portfolio** held at the time.

**Portfolio drawdown**:
The percentage decline of a **Portfolio** from the highest point of its **Time-weighted return** so far. Measuring it on the return keeps a **Deposit** from hiding a loss.
_Avoid_: Price drawdown

**Average buy price**:
The USDT spent on buys divided by the BTC bought, before **Fees**. Sales do not change it.

**Cash share**:
The part of **Equity** held in the **Valuation currency** rather than invested.
