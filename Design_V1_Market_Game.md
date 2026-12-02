# EconCiv V1: The Market Game

## Purpose

The full civilization-scale market game is too big to build in one go. Every attempt so far (V3, then the V4 draft) has run into the same problem: too many systems have to work before we can find out if any of it is fun or stable.

So instead, the plan is to build a series of smaller games that build up and off of each other. Each one is a complete, playable game on its own, and each one becomes the foundation layer for the next.

This document covers V1: a single market, with simulated imports and exports, that plays more like an incremental game. The player runs one firm. Everything bigger (multiple currencies, credit, regions, nations, the full civ layer) is in the Roadmap at the end.

How to read this doc:

- Plain statements are decided.
- **Open question:** marks something that isn't settled yet. Each one has a **Proposal:** with a suggested default. The proposal is a starting point, not a decision.
- Terms in the Glossary are capitalized where they matter, like Pop, AMV, External Market.

---

# The Game in Brief

You are a single firm in a small market. You buy goods, produce goods, and sell goods. The money you earn gets spent on:

- **Expanding the business.** More production lines, more workers, new goods.
- **Developing technology.** Unlocking new processes and goods, or making old ones better.
- **Building Prestige and Influence.** Prestige sways the masses. Influence gives you the king's ear.
- **Stabilizing the market through philanthropy.** Putting money back into the pops' pockets when the market is struggling.

Behind the firm, you are technically a pop too: the owner pop of your firm. That's mostly automatic and you won't manage it directly (see Firm Ownership).

You aren't alone. There are rival firms competing for the same customers, workers and inputs. You can drive them out of business, collude with them, or buy them out. There is also the local government, which is a player in its own right. It isn't something you'd normally drive out or control. You either cooperate with it or appease it, and you pay it regular taxes.

Money in this game is not magic. It is rarely created or destroyed. If you want more of it, it has to come from somewhere, mostly from selling goods outside the market.

It should not be grindingly difficult, but there should be real challenge and risk. Multiple difficulty levels with different starting conditions are planned (see Difficulty).

---

# Core Rules

## Time

- The game runs in **real time with pause**. One tick is one day.
- **Speed controls** are an option the player can set (for example pause, 1x, 2x, 4x).
- The exact length of a day isn't a hard realism goal. One day per tick is the standard because that's what the sim already runs on.
- "Per turn" anywhere in this doc means per day tick.
- Yearly rates, such as births and deaths, are divided by `pop.turn_length`, the turns in one year. It's 365 by default, so each day applies one day's share of a year.

> **Open question:** Can the player queue or issue orders while paused, and do orders apply at the next tick or immediately?
> **Proposal:** Orders can be given while paused and all take effect at the start of the next tick (Player Action step in the Day Tick Order). Nothing changes mid-tick.

## The Market

- V1 has exactly **one market**. All pops, firms and the government live in it.
- Everything else in the world is represented by the **External Market** (see Money and Trade).
- Prices inside the market use the existing AMV supply-and-demand pricing (see Carryover from Existing Code).
- **Prices are quoted in Duckats.** The market's first currency is its principal, and its value is fixed at 1. With one currency there is nothing for it to trade against, so it never moves, and AMV and the Duckat price are the same number. Before the first day, the market counts what one Duckat costs to mint, in time, and sets the value of one unit of time from that. Every opening price is then in Duckats.
- **A shortage only raises a price to its cost.** A good's cost is its dearest method's input cost per unit at today's prices. A rising price stops at that cost plus `market.cost_margin` (default 10%) plus the good's lift, and a price already above it holds. The lift lets a good that stays short pay more than its cost: each day more is sought than offered it rises `market.cap_lift_step` (default 0.01) of the cost times the share of what was sought that went unmet, up to `market.cap_lift_max` (default 3.9, so with the default margin the stop reaches five times the cost, after 390 days fully short), and each day that is not short it falls `market.cap_lift_fall` (default 0.05) back toward 0. A cost of 0.06 with nothing offered lifts its stop from 0.066 to 0.126 over 100 short days, and 20 met days take it back. A step of 0.05 up to 10 times the cost spiralled in the firm tester: tools reached 41 coin, every firm died and workers ended with 3 coin, so the default stays small. A good with no price yet opens at that cost plus the margin, or at one unit of time when it has no cost. A good nobody sold rises by the same step while more is sought than offered. While more is offered than sought it falls by at most `market.unsold_fall` (default 0.5%) a day, a quarter of the largest rise, so a glut wears a price down without collapsing it. Otherwise it holds. Prices can still fall below cost. A good no method makes, or makes for free, has no cost, so its price moves on supply and demand alone.
- **Supply is what is offered.** Prices move on the units put up for sale that day, not on stock held back. A firm offers what it made on the last day plus `firm.stock_offer_share` (default 0.10) of its held output stock. On a day after no run it offers the larger of that share and its average daily sales, up to its stock, so a day without labor still sells. The rest is held and isn't supply. A firm keeps an output buffer of its average daily sales times the days its good takes to decay to `firm.stock_keep_share` (default 0.9) of itself, `ln(0.9) / ln(1 - decay)`, at most `firm.growth_window_days`: about a day for a good losing 10% a day, five days for one losing 2%, and none for a good gone by night. Its demand target takes off only the stock past that buffer and adds back a stock under it. Before this, a firm that missed a day's labor had nothing to sell: fabric and bread sold 5–17% of their usual amount on such days while the market was about 95% short, because only a tenth of the held stock was offered.
- **Unmet demand is averaged.** Each day a good's unmet demand, what was sought less what traded, moves its average one part in `market.unmet_window_days` (default 7). Plans that ask how much more would sell read the average, not one day.
- **Returns come in three kinds.** A real return is what an actor got yesterday. An expected return is today's prices times yesterday's sales. A potential return is today's prices times selling everything it could make. An actor may weigh potential to take an educated risk, but it must not plan as if potential were what it will receive: plans and profit checks use real or expected returns.

## Goods

V1 uses a handful of goods (see Suggested V1 Scope). Goods keep their V3 rules: an id, a name, a decay rate, tags, and the processes that make and use them. Labor is a good that firms buy from pops (see Labor). The trade facilities and longshoremen behind imports and exports also run on pop labor (see Trade Facilities, Transport and Tariffs).

- **Durable goods wear.** A durable good, such as clothes, huts or tools, meets a desire by being used, not eaten. The pop keeps it and it wears out at the good's decay rate each day, so the pop buys only what wore out. Fresh units skip their first night. A good can also wear from use: on a day a process uses a unit as capital, it loses the good's `wear_rate` on top of its decay. Wood tools decay 2% a day and wear 3% more on a day of work, so an idle tool lasts about 50 days and one in daily use about 20. Before this they lost 10% a day either way, and a firm holding spare tools paid for their rot as if they were at work. Other goods have no wear yet. Their makers yield few per run to match: pops make 1 clothes from 2 fabric, the Clothes Mill makes 5 clothes and the Tool Shop 4 wood tools a run, and the cloth chain behind them yields half what it did.
- **Adornment goods.** Jewelry is a second use for gold beside coin. Bronze jewelry is a cheaper kind cast from bronze. Both, and the bronze mirror, meet an adornment luxury desire by being kept, and they wear at their decay rate.
- **Bread and beer keep about a week.** Both lose 10% a day. At 30% and 22%, a bakery or brewery that missed a day of labor lost most of what it held before it could sell it, so the town's food swung with every labor gap. A bakery's run of 120 loaves and a brewery's 80 pints stay: firms run fractional iterations, so the run size only sets the ratio of inputs to output.

---

# Money and Trade

Money is the heart of V1. V1's one coin is the **Duckat**, a gold coin named as a nod to the ducat. Players may be able to rename the currency later. The core idea: **money is conserved**. It moves between actors, and it is only created or destroyed in a few named ways. Pops in the market are not "magic boxes" that produce or swallow coin.

- **A currency is money the market takes.** A good counts as currency only when it is tagged money and is on the market's currency list. A currency divides to `CURRENCY_STEP` and a line that makes it counts what it made as income. A money-tagged good the market does not take, such as grain beside Duckats, trades in whole units like any other good, and a line making it is weighed on its expected sales. Grain keeps its money tag so a market can still take it as currency.

## The External Market

- The External Market stands in for the rest of the world.
- It is treated as **effectively infinite** in both supply and consumption. There is **no hard cap** on how much can be bought from it or sold to it. What limits trade is the market's own trade capacity (see Trade Facilities, Transport and Tariffs).
- It has its own prices, one per good, and those prices have their own **randomized fluctuations**.
- Imports and exports do move External prices, but much more slowly than the internal market. Roughly **1000 times slower**.
- Because it absorbs far more and barely moves, the External Market is the **primary price stabilizer**:
  - If local prices are inflated, goods get imported and coin flows out of the market, which brings prices down.
  - If local prices are depressed, goods get exported and coin flows in, which brings prices up.

> **Open question:** What does "1000 times slower" mean in mechanical terms?
> **Proposal:** The External price for a good uses the same AMV step as the local market, with its sensitivity to excess supply or demand divided by 1000. Its random fluctuation is a separate small random walk with a mean pull back to a base price, so it doesn't wander off over a long run.

## Trade Facilities, Transport and Tariffs

Shipping in and out isn't free, and it needs people.

- **Transport and tariffs.** Moving goods in or out costs transport, and the government can charge tariffs. Together they open a **band** around the External price: imports cost more than the External price, and exports earn less. Local prices are free to move inside that band. Once a local price leaves it, trading with the outside becomes worth it, and goods and coin start to flow.
- **Trade capacity.** There's no hard cap, but there is a **capacity**, based on the market's ability to staff and maintain its trade facilities (docks, warehouses and the like). More staff and better facilities mean more goods can move per day.
- **Longshoremen.** Local longshoremen are always needed to load and unload. They are local pops hired for wages, the same as any other labor. So a labor shortage can also throttle trade capacity, and with it the External Market's price stabilizing. That is intended risk.
- **Traders.** The traders (ships, in this case) are the actors who act on price gaps. A trader can be **locally run or foreign run**, and its **crew can be local or not**. Traders buy where it's cheap and sell where it's dear, paying transport, tariffs and longshoremen as they go.

Because of this, coin crosses the market's border in more ways than just paying for goods. Anything paid to a foreign actor leaves the market, and anything a foreign actor pays inside the market comes in. See Money Accounting.

> **Open question:** How are trade capacity, transport cost and the tariff band calculated?
> **Proposal:** Each trade facility has a daily throughput in Bulk, scaled by how many of its longshoremen and maintenance staff are filled and by its upkeep being paid. Transport is a per-Bulk cost paid to the trader's crew. Import price = External × (1 + transport + tariff), export price = External × (1 − transport − tariff). Facilities are built and expanded like any other firm investment, by the government or by firms.

> **Open question:** Who runs the traders at the start, and how much of the trade is local versus foreign?
> **Proposal:** Every run starts with a few foreign-run traders with foreign crews, so trade works on day 1. Local firms (including the player) can build or buy ships and hire local crews, which keeps the crew wages and trading profit inside the market. Foreign traders fill whatever capacity local ones leave unused. Difficulty can set the starting mix.

## Where Money Comes From (Sources)

1. **Exports. Always available.** Selling goods to the External Market brings new coin into the market. This is the one source that every run is guaranteed to have. More broadly, any coin a foreign actor pays inside the market (a foreign trader paying local longshoremen, tariffs paid by foreign traders) comes in the same way.
2. **Government deficit printing.** The government can go into debt, money-printer style. When it spends more than its treasury holds, it prints the difference and keeps track of the debt. This is not true government lending: nobody lends it anything, it just tracks its negative balance. The debt still costs the government (see Government Debt).
3. **Minting. Not in every run.** Some runs have a way to mint coin (for example a metal deposit and a minting process). It is certainly a source of new money when it exists, but it is not guaranteed. Duckats a pop crafts on its job are minted coin too.

## Where Money Goes (Sinks)

1. **Imports.** Buying goods from the External Market sends coin out of the market. So does any coin paid to a foreign actor (a foreign crew's wages, a foreign trader's profit carried home, the government's interest and debt repayments to its foreign holders).
2. **Decay (optional).** A tiny daily loss on every coin. It is set as the Duckat's decay rate, which is 0.000001 a day for now, about 0.1% of the coin in 1000 days. At 0.001 a day it took about 63% of the coin in 1000 days while little was minted to replace it. It will be revisited once minting comes back. It's **optional, with a tunable rate**, which becomes a player option later. It can be turned up, but it should never be a major factor, and it can be removed entirely.
3. **The last pop dying.** A dying pop with no other pop in the market to merge into is removed with its coin (see Pop deaths under Transfers).

## Later Sources and Sinks (Not V1)

These are improvements for later versions, not V1 requirements:

- **A bond market and true government lending.**
- **Fuller central bank policy** beyond deficit printing (deliberate burning, interest rates).
- **Loans and credit.**
- **Alternative or competing monies.**

## Transfers (Not Creation or Destruction)

Everything else just moves coin from one actor to another inside the market:

- **Wages.** Firms, traders and the government pay pops for labor. This includes researchers, builders, longshoremen and local crews.
- **Ownership.** Firms pay their owner pops (see Firm Ownership). Buyouts pay the bought firm's owner pops.
- **Purchases.** Buyers pay sellers for goods inside the market.
- **Philanthropy.** Firms give coin or goods to pops.
- **Government welfare.** The government gives coin to pops.
- **Taxes and tariffs.** Firms (and possibly pops) pay the government. Tariffs paid by local traders are a transfer too.
- **Firm-to-firm deals.** Tech sales, collusion payments.
- **Lobbying, bribes and corruption.** Coin paid to the government's coffers or to the government's pops.
- **Pop deaths.** A pop that falls under one household merges into the most similar other pop in the market and takes all its goods, coin and firm shares with it. Most similar is same species and culture, then same species, then same culture, then any pop. A lower pop id breaks a tie.

Pops get money with which they can buy goods from **wages, ownership, philanthropy and government welfare**. That's what makes them not magic boxes: if nobody pays them, they can't buy.

- **Buyers shop in a random order.** Each market day, firms buy their inputs in an order drawn at random, and then pops shop in an order drawn the same way, so no buyer comes first every day by its id or its wealth. Each purchase still draws its seller at random, weighted by what each seller has left on offer. The draws come from the day's random number generator, seeded from the turn, so two runs of the same world match. Before this, firms bought in id order, so the Joinery, the last firm, got no tools in a tool shortage, and pops shopped wealthiest first.
- **Pops sell their own surplus.** Pops make their basics through subsistence and sell the small excess, and their crafts, into the market. That's a transfer from the buyer, and it stays small next to wages and ownership. Laborers whose work leaves no time to make their basics buy it. Owner pops don't run subsistence: they live off their firm and buy what they need. Firms buy some of the surplus as inputs and sell it on as higher-order goods. Subsistence itself is not reduced to push pops into the market.
- **Pops eat their own stock.** A pop meets its basic and common desires from goods it holds, then its luxuries. Luxuries start only once basic and common are met, when it eats and when it shops. Each luxury repeats level by level, so a pop that can afford more of a luxury wants more of it. Subsistence makes less for a desire the more days of it the pop already holds, and nothing at `pop.subsistence_stock_days` (default 5) days. The time it no longer needs stays idle, so a pop eats down its pile instead of letting it rot.
- **A desire can lean on one good.** Each good in a desire is first filled toward a minimum share, by default 1 / (`pop.desire_share_minimum_divisor` × goods), and can fill up to 1 / divisor of the desire plus that share. A good can name a lower minimum, down to 0, and the share it gives up raises how far each other good can fill. In the testers, clothing names 0 for cotton, thread and fabric, so pops fill it with clothes first, up to the whole desire, and use raw cloth only when clothes can't cover it. These implicit minimums and caps apply from tier `pop.desire_share_minimum_tier` (default 1, common) up. A basic desire takes none, so it splits by price alone and its cheapest good can meet all of it. With a quarter of sustenance held for bread, bread was about 56% of its cost while grain sat in glut on 70% of the days sustenance went short, and 64% of pop-days left a basic desire short.
- **A desire splits by price.** With `pop.desire_share_by_price` (default on), each level of a desire with several goods is split among them in inverse proportion to their cost per satisfaction: goods at the same cost take the same share, and a good at half the cost takes twice the share. Each share is held between that good's minimum and its cap, and what a good pushed to a bound gives up or takes is split among the others by the same weights. The goods are bought cheapest first; a good that can't be had passes its miss to the next, and when the level is still short each good is tried again up to its cap. Before this, the cheapest good aimed at its cap and every other at its minimum, so a small price gap moved a whole desire from one good to another, and the dearer good's seller lost most of its buyers at once. Off, it works that way again.
- **Pops scale back what doesn't sell.** A pop offers everything it isn't keeping for itself. Every `pop.offer_window_days` (default 3) days it looks at each good it offered: if it sold less than `pop.offer_sold_share` (default 0.5) of what it offered, it multiplies the share it offers by `pop.offer_cut` (default 0.5), down to `pop.offer_scale_min` (default 0.01). A window that sold enough divides the share by the cut, up to all of it. Coin, time and goods gone by night, such as labor, are always offered whole, since holding them back saves nothing.
- **Pops plan work in small steps.** A pop's job lines run in whole steps of `pop.plan_step_share` of its morning time grant (default 1%). The spare time it keeps for desires and hauling also moves by one step. A line that votes to grow or shrink moves as many steps as bring its output to what it sold yesterday, plus, when it grows, its share of the bids the market left unmet (its share of the volume, or all of them when nothing traded). A step counts for the units the line has been making per unit of time, with the optional inputs and skill its runs drew, not the recipe's amount; the recipe counts only before the line has worked. Counting the recipe sized labor at 0.75 units an hour while skilled runs made 2.25, so a labor line that restarted made a median 3.2 times what firms then bought, and 74% of restarts were back at no time within 4 days. A line votes to grow only when the pay it can expect, the profit per time the switch rules weigh, beats what the next step of subsistence would make; the recipe's own profit, which leaves out a skill's larger output, held labor back on 38% of its working days, even while its good was short and paid twice subsistence. It moves at least one step and at most `pop.plan_max_steps` (default 5) a day. The other moves, such as giving a step to a better-paying line, stay one step. Small steps let a pop match a small market's demand without big overdraws, and several at once let it get there quickly. A line growing from no time starts on one step, so a pop that returns to work grows from what sells rather than jumping to every unmet bid. A line whose good is short keeps at least one step through cuts and step-downs, so the good's only seller doesn't leave a short market. When both of a pop's lines could take a step from the other, the better-paid one is weighed first. Before these, a labor line restarted at a median 3 steps, cut itself back to none within days, and returned on the idle-share vote, so most labor types flickered on and off every two days, and half of firms' idle days fell on days their labor had no seller at all.
- **Pops cut work that doesn't sell.** Every `pop.craft_window_days` (default 3) days a pop compares what each job line, craft or labor, made with what it sold of that output. If it sold less than `pop.craft_sold_share` (default 0.5), the line is cut, and the time goes to subsistence. The share of its time steps it loses is the larger of `pop.craft_cut` (default 0.5) and `pop.craft_unsold_cut` (default 1) times the share of its output that did not sell, at least one step. At the default a line keeps about the share that sold, so a line that sold a tenth keeps a tenth of its steps and one that sold nothing loses them all. The line then stays down until a window sells at least `pop.craft_recover_share` (default 0.9) of what it made or more of its output is sought than offered. A pop that owns a firm runs no subsistence, so a cut leaves it at least `pop.craft_min_steps` (default 1) steps.
- **Pops move time to better-paid work.** A pop with two job lines compares their profit per unit of time, the value of what a run makes less its inputs, over its time. An output nobody can buy, such as the skill a labor run makes, adds nothing to that value whatever price it carries, so a labor line is worth only the labor it sells. In the firm tester skills held prices of 3 to 30 that only drifted down, so labor read as 1 to 5 coin an hour while it sold for 0.00075 an hour at the 0.001 floor, and no pop left it. A craft's output is valued at what actually sells: each line keeps a sell-through, the share of what it made that sold, averaged with the newest day weighted `pop.craft_sales_weight` (default 0.2), and the comparison counts only that share of the output. Labor counts the same way, at its expected return rather than all it offers. Its potential is today's price times what its runs have actually made per unit of time, with the optional inputs they drew, such as a skill. A skill has no price and a run gives it back, so it costs nothing; its worth shows as the larger output, and the time spent building it is already spent. The labor line is worth the higher of that potential times its sell-through and today's price times the units it has sold per unit of time worked, never more than the potential. A line's sell-through divides what sold by what its runs really made, optional inputs' extra output included. Money counts in full, since the coin made is the income. A good that is short counts in full too, since what is made would sell. A line that earns under `pop.switch_share` (default 0.5) of the other's gives one step of time to the other, unless the other is held from a sales cut or barred by subsistence. A line whose good is short takes that step from a line paying up to twice its profit. A line that makes money isn't cut for unsold coin, since coin isn't sold and making it is the income. A line that earns under `pop.switch_share` of what the next step of subsistence would make per unit of time gives one step back to subsistence, unless its good is short, so a pop works less at labor or a craft that pays poorly. That marginal value (`Pop::marginal_subsistence_per_time`) scales each desire's subsistence goods down by the stock the pop already holds of them, so subsistence that would only add to a full stock is worth little, and the time's opportunity cost is what it would really add.
- **Pops sell a good when another serves the same desire for less.** Each morning a pop compares the goods that can meet each desire by Duckats per unit of satisfaction, the price over the efficiency. A held good isn't kept for that desire when another good offered yesterday costs at most `pop.swap_price_share` (default 0.8) of it. The pop offers that good and buys the cheaper one when it shops, for example selling grain to buy bread as bread's price falls. If the cheaper good runs out, the pop still eats what it didn't sell.
- **Every pop starts with coin.** On the first day each pop holds at least `pop.starting_coin_days` (default 10) days of its basic desires in Duckats, so it can buy from day 1. That coin is the opening stock, not a source on the ledger. The firm tester starts pops with 30 days.
- **Firms haul what they buy.** A firm that can't carry a purchase buys transport, such as cargo, on the market. When nobody offers any, the cover it still needs counts as sought on the transport good with the most cover per Duckat, so the pops that make it see a shortage.
- **Firms compete with subsistence.** A firm plans a good pops also make for themselves like any other good. Subsistence is valued at market prices (`Pop::subsistence_per_time` prices the goods a pop's subsistence would make), so a firm that sells a basic or common good cheaply lowers what subsistence is worth, and pops' planning moves time to craft or labor when those pay more per unit of time. A firm that uses such a good as an input, such as a mill using grain, buys it from pops.
- **Subsistence rents land.** Land is finite: no process makes it, and it doesn't wear. In the firm tester the Landowner firm holds all 2000 land, more than subsistence needs, so later uses have room. Its rent land line holds each unit as capital and yields a day of that unit's use, land use, a good gone by night, so the land stays with the firm and only its use is sold. A firm line that needs only capital costs nothing more to run, so it runs its capital each day up to `firm.rent_offer_share` (default 1) of what buyers sought of its good the day before, and holds back the rest. A landowner offering every unit would glut the market and drive rent to the floor; offering only what was sought keeps the price where buyers set it. Land needs upkeep to yield well, but is never lost without it. In the firm tester unkept land yields a quarter of a land use a day. Upkeep, half a farmhand labor per land per day, brings it to a full land use, and improvement, four times that work as two craftsman labor, doubles that to two. Both are optional inputs of rent land that the Landowner lists, so it buys them the way any firm buys an optional input, when the output they add is worth more than they cost, and they give it labor to buy, sending some of its rent back to pops as wages. It plans its runs at what its runs have been yielding (`Firm::realized_per_run`), so upkeep lets it serve the same rent from less land, and land it couldn't keep up is offered at what it really yields. Before it has run, it plans at what a run with those inputs would yield (`Firm::planned_per_run`). Planning at the listed yield had it offer as little as an eighth of the rent sought whenever it couldn't buy the upkeep, and rent spiralled from 0.07 to 3.7 a land use in a run with tool wear. Subsistence needs `pop.subsistence_land` land use per household for a whole day of subsistence (default 0, which needs none; 1 in the firm tester). A pop rents its land first when it shops, for the subsistence rate it plans, while the rent is at most what a unit of land is worth to its subsistence (`Pop::subsistence_land_value`), and only as much as its purse covers. That night the land use it holds becomes its rented land, and the next morning's subsistence spends it. Rented land short of the need cuts the subsistence rate to the share it covers, and the time left over stays idle. The rent comes off what subsistence is worth per unit of time, both a whole pass and the next step that splits and line switches weigh, so as pops grow and rent rises, crafts and labor pay more next to subsistence. Rent is an ordinary sale, coin from the pop to the firm, so the ledger books nothing new. Crafts don't need land yet, since their processes are world data. Still to come: ownership and finite goods, goods that are few and alike but have many direct and indirect uses such as land, get their own market apart from the open market, where they are bought, sold and invested in. The one landowner renting on the open market stands in for that market until then.

## Spending Pays Someone

Because money is conserved, **every coin a firm spends goes to some actor**. Nothing vanishes into a "cost".

- **Research.** Research means hiring people to do research. The money goes to their wages, plus any goods the research uses up, which are bought from whoever sells them.
- **Lobbying.** The money goes to the government's pops (officials) or into the government's coffers.
- **Expansion.** Hiring builders (wages) and buying materials (purchases). Upkeep on what's built works the same way.
- **Market research.** Hiring pops to do the survey and study work (wages).
- **Prestige.** Earned through philanthropy (straight to pops) and through public works and events, which pay wages and buy goods.
- **Influence.** Earned through lobbying and favors, which go to the government's coffers or its pops, as above.
- **Bribes, corruption and thugs.** Paid to the pops who take them.

## Government Debt

- The government tracks its **treasury balance**, which can go **negative**. The negative part is its **debt**.
- When it has to pay and the treasury doesn't cover it, it **prints** the coin it needs, and the debt goes up by the same amount.
- Since it can always print, it can always pay. Debt still costs it, in three ways.

### 1. Debt-to-GDP and Stability

- The bigger the government's **debt-to-GDP ratio**, the more **unstable** it becomes.
- There's **no strict cap or failure point**. Instability just keeps rising with the ratio until the government breaks (see Regime Changes and Game Overs).
- It **can recover**. Bringing the ratio back down brings stability back up.

### 2. Interest

- The government **pays interest on its debt**, and that eats more and more of its tax revenue.
- If interest payments **eat the whole budget**, that's a **hard crash signal**. The government needs **immediate budget fixes** (raising taxes, cutting spending), or other consequences follow.
- **Nobody inside the market receives the interest.** In V1 the government's debt is always held abroad, so interest is paid in real coin out of the treasury to foreign holders. It leaves the market as a border outflow, and it doesn't reduce the debt.
- If the treasury can't cover the interest, the government prints to pay it. That adds to the debt, and it's exactly the hard crash spiral.

### 3. Inflation (secondary)

- Printed coin is real new coin chasing the same goods, so it pushes prices up. Some of it leaks out through imports as local prices rise into the import band, so the External Market partly absorbs it.
- Inflation **hits poor and fixed-income pops** hardest and makes them **angrier**. That feeds pop mood, then stability and revolution risk.
- **The Cantillon effect.** The first receivers of new money (whoever the government pays with printed coin) get its full value before prices rise. Everyone else gets it after prices have risen. That's effectively a **wealth transfer**, and it can make the problem worse.

> **Open question:** How are GDP, the interest rate and the crash consequences worked out?
> **Proposal:**
> - **GDP** is the rolling yearly value of goods produced in the market at local prices.
> - **The interest rate** is a small base rate that rises with the debt-to-GDP ratio.
> - **Crash consequences.** If interest goes past 100% of revenue for some days, the government enters a budget crisis: a big stability hit each day, welfare and its own wages are cut automatically, and regime change becomes much more likely until it's fixed.

> **Open question:** Does the government ever pay down the principal?
> **Proposal:** When the treasury runs a surplus, the government may pay down debt by paying its foreign holders. That coin leaves the market as a border outflow and the debt falls by the same amount. Whether it bothers is up to its personality.

## Money Accounting and the Invariant

The money supply should balance exactly every day. For each day:

```
total_coin(end of day) = total_coin(start of day)
                       + border_in        (exports, coin paid in by foreign actors, coin brought by immigrants)
                       - border_out       (imports, coin paid to foreign actors, coin taken by emigrants,
                                           government interest and debt repaid to foreign holders)
                       + coin_minted
                       + coin_printed
                       - coin_decayed
                       - coin_pruned      (coin of a dying pop with no other pop to merge into)
```

total_coin is the sum of coin held by every pop, firm, local trader and the government, counting only positive holdings. The government's debt is tracked separately, and a second check holds alongside the first. debt_repaid is the part of border_out that pays down the debt's principal:

```
debt(end of day) = debt(start of day) + coin_printed - debt_repaid
```

Foreign traders, foreign crews and the government's foreign debt holders are outside the market. Coin they hold isn't counted, and every coin that moves between them and a local actor is a border flow.

**Invariant test idea:**

- Run a test scenario for N days (say 1000).
- Each day, sum all coin everywhere and record each flow above.
- Assert that both equations hold within floating-point tolerance (something like 1e-9 relative).
- Run it once with decay, minting, printing and migration all off, where total coin must only change by border_in minus border_out.
- Keep it as a debug check every tick in debug builds too, so any new feature that creates or deletes coin by accident gets caught immediately.

Ledger: each flow is recorded per day so the player (and we) can see them. That ledger also feeds market research and the government's view of the economy.

> **Open question:** Do non-coin goods follow the same conservation rule?
> **Proposal:** No. Goods are made by production and destroyed by consumption and decay, same as V3. Conservation is about coin only. Goods only matter here in that importing and exporting them moves coin.

---

# Pops

Pops are the market's customers, workers and owners. They use the existing pop engine: desires, households, savings, and sentiments.

## What the Player Sees

- **Aggregate demand.** Always visible. What the market as a whole wants and is buying.
- **One pop sample per turn.** The player can look at one pop, picked at random, each turn.
- **Market research.** Seeing more than that costs money. Research buys a deeper look: more pop samples, demand broken down by group, wage expectations, mood, and so on. The money goes to wages for the pops doing the research.

> **Open question:** What exactly does market research reveal, and how long does it last?
> **Proposal:** Research comes in tiers. Each tier is a purchase that gives a report snapshot (more samples, then breakdowns by pop group, then desire details and forecasts). Reports go stale over time and have to be bought again. Rivals can buy research too.

> **Open question:** Is the random sample free and automatic, or an action the player takes?
> **Proposal:** Free and automatic. One random pop's card shows up each tick. The player can pin a sample to compare against later ones.

## Labor

- Firms hire pops as workers **from the same market**. Labor is not abstracted.
- That means you can run into a **labor shortage**. If everyone is employed or nobody will take your wage, you can't produce. That includes longshoremen, so a shortage can slow trade too.
- Wages are the main way coin flows to pops.
- **Firms hire through the market.** Labor is a good made by a pop's labor line, such as farmhand labor from time and farming skill. Skill sets how much labor an hour makes. In the firm tester a labor run takes 1 time and makes 0.75 labor; its skill is optional at 4 per run and triples the run, and the bonus covers the share of runs the skill held covers. So a pop with no skill makes half the labor of a pop holding the normal 2 skill per run, and one holding twice that makes half again. Each skilled run returns the skill fed plus a tenth, and every run adds a flat 0.1 on top, so a pop starting from none reaches the normal level in about two weeks and twice it in about three, against the skill's 5% daily decay. A firm buys the labor its planned runs need at the labor price, and that payment is the wage. A firm that can't buy the labor runs only what it bought. A pop weighs its labor line against its craft by profit per unit of time, like any two lines.
- **Firms spread over labor types.** Each firm hires the labor its work is closest to, so one labor good doesn't carry every firm. In the firm tester, each firm hires a labor of its own trade: farmhand for Agribusiness, picker for the Cotton Farm, spinner for the Thread Mill, weaver for the Fabric Mill, millhand for the Clothes Mill, craftsman for the Tool Shop, kitchen for the Granary, baker for the Bakery, brewer for the Brewery, and joiner for the Joinery. Each labor has a seller from the start, so it trades and a split pop can choose it. Spinner, weaver and baker labor have two, since one seller alone bounced between selling and not. Each tester recipe takes twice the labor it was first given, so firms draw more of the pops' time, and its runs still beat subsistence on time per unit. Three times the labor starved most firms of sales. The Joinery makes furniture from wood, a good only it makes, for the common furnishing desire, so every pop that wants furniture buys it from a firm, and the time behind it is joiner labor. The wood pop and the buckets pop sell joiner labor. No firm starts making coal or water, which pops otherwise only make by craft and subsistence, so the tester adds a coal mine (20 miner labor for 50 coal) and a water works (8 carrier labor for 80 water), each with a wood tool, at the same labor per craft hour as the other recipes, for a founder to open when either stays short. The iron pop sells miner labor and the clay pop carrier labor, so both trade before any such firm opens. A firm can't run a pop's craft: a craft spends the pop's own time, and a firm holds no time, so it would finish no run. So every craft whose good a desire targets, or that feeds such a recipe, has a firm recipe too, industrial so a founder can open it when the good stays short, at the same labor per craft hour, with the craft's goods and a wood tool. It hires the labor of the craft's skill: craftsman labor for woodworking (wood, cabins, huts, buckets), and potter, smith, metalworker and goldsmith labor, new in the tester, for pottery (clay, pots), smithing (iron, iron tools, blades), metalworking (copper, tin, bronze, bronze tools, mirrors, bronze jewelry) and goldsmithing (gold, gold tokens, jewelry). The pots pop sells potter labor, the iron tools and blades pops smith labor, the bronze and bronze tools pops metalworker labor, and the gold pop goldsmith labor. No firm starts with one of these recipes. Pops had dropped the cabin, cloth and bucket crafts as losses by day 55, so before these recipes cabins had no maker and huts one pop.
- **Households split off to work.** A pop is never turned over to labor at once. Instead, some of its households leave to form a new pop that works labor. Each day a listed pop with no labor line and no firm share weighs every labor good, at its pay scaled by the share of what is offered that sells on the market (its salability), against its best other use of time: the next step of subsistence, or a craft it runs at what that craft actually sells. A labor that pays more counts once it has traded enough days in a row that the wage it sees is a real market price. A labor paying just that rival needs `pop.labor_trade_days` days (default 30); one paying more needs that times the square of the rival over its pay, rounded up, and at least `pop.labor_trade_min_days` (default 3), so a labor paying twice as much needs 8 days and a large gain splits within days. It takes the labor paying the most per unit of time among those. A pop splits only while it holds at least `pop.split_min_households` households (default 25), so a small pop is never cut down. Then `pop.labor_split_share` of its households (default 0.1, at least one) split off into a new pop with their share of its coin and of its skills, so the workers keep the skill their labor uses. The new pop keeps the old pop's craft line, scaled to its share of the households, beside that labor line, starting at one plan step; a pop with no craft gives it only the labor line. The old pop keeps its job and waits `pop.labor_split_wait_days` (default 10) before it may split again. At most `pop.labor_splits_per_day` pops (default 1, 0 for no limit) split off to one labor in a day; later pops that day take their next best labor, so pops that all see the same prices don't pour into one labor. A share of 0 turns splitting off.
- **Dying crafts consolidate.** Each day before splits, a pop running both a craft and a labor line counts the days in a row its craft finished no run. Once that reaches `pop.craft_dying_days` (default 30, 0 turns this off) the craft is dying. It also keeps the craft's revenue (units of its output sold times their price) and input cost (the required inputs its runs spent, at market price) for each of the last `pop.craft_loss_days` days (default 30, 0 turns this off). Once it holds that many days and the revenue is below the cost, the craft is dying too, since losing money on a craft is a sign to seek better work. A pop with no firm share drops a dying craft. It merges into a compatible pop working the same labor: one whose craft is not dying, the craft paying the most per unit of time first, else one that works the labor alone, lowest id breaking ties. With no such pop it empties its craft line and joins a matching pop if one exists. Each drop is recorded in `Market::craft_drops`.
- **A new labor pop merges into a pop it matches.** Two pops match when they share species, culture and subsistence type, both or neither have a population cap, both are on the market or neither is, neither holds a firm share, and their job lines run the same set of processes in any order. Owners never merge, so each firm keeps its own owner. The new pop merges into the matching pop with the lowest id. That pop takes its households, goods and coin, adds its population cap, and scales its desire amounts and job targets to the new population. Coin only moves between listed pops, so the ledger books nothing. The merged pop leaves the market as a merge.

> **Open question:** How are wages set?
> **Proposal:** Labor is priced like any other good, by AMV. Firms post jobs with a wage, pops take the best offers for their time, and the labor price moves with supply and demand. Strike breaking (if enabled) lets a firm keep running during a labor dispute at a reputation cost.

## Owner Pops

- Every firm is owned by one or more pops (see Firm Ownership).
- Owner pops **receive dividends out of the profits** of the firms they own. That's a fourth way pops get money, beside wages, philanthropy and welfare.
- An owner pop is still a pop: it has desires, buys goods and has a mood. It **spends its money on its own desires**, so dividends flow back into the market.
- **Owners buy from their own firm like anyone else.** An owner pop can buy its basic goods, or anything else, from the firm it owns. It pays the market price, the coin goes to the firm, and nothing is handed over for free. Its own firm is just one more seller in the shop.
- **Owners save less between luxury levels.** A pop shops basic, then common, then luxury one level at a time, and holds days of basic savings between them: 1 after basic, 3 after common, 5 after the first luxury level, and then a step for each further level. The step is `pop.luxury_save_step_days` (default 2), and for a pop that holds a firm share it is `pop.owner_luxury_save_step_days` (default 1), so owners send more of what their firms pay them back into the market.
- **Idly wealthy pops still spend.** An owner pop that loses its firm (bought out or failed) doesn't just sit on the coin. It keeps buying for its desires. The savings requirements of new pops, as in older versions, keep it from going broke immediately, but it will run out eventually.

## Migration

Migration is **not off** in V1. But it needs to be reworked to be more abstract, so that people coming in and going out isn't as easy as just buying labor from the exchange.

> **Open question:** How does the abstract migration work?
> **Proposal:**
> - Each day the market has an **attractiveness** score for each kind of pop, built from wages, prices of basic goods, pop mood and stability, compared against an External baseline.
> - A positive gap builds **slow pressure**, and immigrants arrive in small batches after a delay. A negative gap does the same for emigrants. Firms can't hire people from outside directly.
> - Government policy (open or closed borders) and trade capacity (people arrive and leave by the same routes) can scale the flow.
> - Immigrants bring a little coin and emigrants take their savings with them. Both count as border flows in the ledger.

## Pop Mood

Pop mood uses the existing five-part sentiment (happiness, contentment, anger, fear, hope). The market's overall mood feeds the government's favor and stability, and the revolution risk (see Government).

---

# Firms

## The Player Firm

The player is one firm. It buys, produces, and sells. Its spending options are: expansion, technology, Prestige, Influence, and philanthropy (see The Game in Brief). Each of those pays someone (see Spending Pays Someone).

## Firm Ownership

- **Firm owners are pops.** One or more pops own each firm, and the firm pays them.
- **The player is technically a pop too**, the owner pop of the player's firm. That's mostly automatic: the player runs the firm, and the owner pop just lives off what the firm pays it.
- Owner pops can **start new firms**. A pop with enough coin can found one.
- **Firm founding is in V1, in a simple form.** It's needed to some extent for turnover and healthy long-term competition as new potential industries form.
- **First founding rule.** After planning each day, at most one firm is founded. The good is one that has been short at least `firm.found_short_days` days in a row (default 10, 0 turns founding off), that no living firm makes, and that an industrial process makes as its first output. The longest short wins. The founder is the pop with no share in a living firm and the most spare coin: its holding less `pop.starting_coin_days` of its basic day needs. That spare must be at least `firm.found_capital` (default 500), and the pop needs at least `pop.split_min_households` (default 25) households, the same minimum a labor split needs. A tenth of a founder of that size is 2.5 households, and the owner wage covers all of them. A tenth of a fifty-household worker pop is five, which gives an owner a larger wage and the people to own a firm it refounds. The firm tester's starting owners are five households each. The founder pays the capital into the new firm and splits `firm.found_share` of its households (default 0.1, at least one) off into a new owner pop with their share of its coin, the way a new pop is built out of an old one. The owner pop owns all of the firm, which runs that process at `firm.min_line_target`. Coin only moves between listed actors, so the ledger books nothing. A good that a living firm already makes can found another firm too, at a lower rate: it must have been short `firm.found_served_short_days` days in a row (default 30, 0 turns this off), at least one firm making it must have made a profit that day, and no firm can have been founded for it in that many days. A good no firm makes goes first. A founding must be viable: the capital has to pay for `firm.found_viable_days` (default 5, 0 skips the check) days of the firm's least output, its inputs at today's prices plus the owner's wage, with capital goods bought only once. Its least output must also make money at today's prices: the expected revenue of a day's runs less the inputs they spend, the day's depreciation of the capital they keep (its amount at today's price over its life in days), and the owner's wage must be above `firm.found_min_margin` (default 0). The expected revenue counts each output only up to the good's average unmet demand, at today's price, so a new firm is not assumed to sell output nobody is waiting for, and one busy day doesn't found a firm. A good that fails either is passed over for the next. A pop that founds a firm waits `firm.found_cooldown_days` (default 30) before it may found another. An owner whose firms have all died can found again: with the spare coin and a viable good, it pays the capital and owns the new firm itself, keeping all its households, so its owner wage in the checks covers all of them. Owners with a living firm still can't found. Still to come: choosing among several processes, personality, chance, and more than one founding a day.
- **Owners are paid a wage, then a dividend.** Each owner gets its fraction of both, and the payment comes at the start of the market day, before the firm trades.
  - **The wage** is a multiple of the owner pop's basic day needs: the cost of one day of its basic desires at market prices, for all of its households. A larger owner pop gets a larger wage. The multiple is `firm.owner_wage_basic_days` in the config, default 3. The wage is capped at the firm's recent margin: each morning the firm records the day before's sales less its input cost, rot and depreciation, keeping `firm.owner_wage_margin_days` days (default 30, 0 for no cap), and the wage is at most their average, and nothing when that average is a loss. A firm that earns little pays its owner little instead of paying out its capital.
  - **Rot is a loss.** Each night, after goods decay, a firm books everything that rotted, at today's prices, as its rot cost: spoiled inputs, unused labor and unsold stock alike. It counts against the day's profit and margin like input cost, so it lowers the owner-wage cap and the dividend, and a firm that loses more to rot than it clears plans as a losing firm. Capital wear mattered most: the bread works bought about 481 in tools over its life, of which about 474 rotted at 10% a day, and about 262 of its bread rotted unsold, none of which its margin saw before. A firm can carry some rot and still pay out, but rot always lowers its pay and its plans.
  - **Capital depreciates.** A firm's capital, a good one of its lines keeps as a required capital input and none of its lines makes, is not booked as it rots. Its cost is spread evenly over its working life instead, one over its decay rate plus its wear rate in days, rounded up: a wood tool that decays 2% and wears 3% a day is depreciated over 20 days. Each tool a firm buys is depreciated at the price it paid, and the capital it holds on its first night at that day's price. The day's depreciation counts against profit and margin like rot, and so against the owner-wage cap, the dividend and planning. Capital a firm makes itself, like the Tool Shop's tool, is split from its sale stock on the books only: each night the units its lines keep as capital are booked as its own tools, moved over from stock at that day's price when they fall short, and depreciated like bought capital. Their share of the night's rot is not booked; the rest of that good's rot is unsold stock and is.
  - **The dividend** is a share of the firm's profit from the day before. Profit is sales less input cost, rot, depreciation and the owner wage. The share is `firm.owner_profit_share` in the config, default 0.10. It comes out of profit, so a firm that made no profit, or whose average margin over its last `firm.owner_wage_margin_days` days is not positive, pays no profit dividend, and a failing firm keeps its coin through a downturn. On top of that, a firm pays out coin it doesn't need: it keeps a buffer of `firm.dividend_buffer_days` (default 20) days of its running cost, the average of its last `firm.dividend_cost_days` (default 30) days of input cost plus owner wage, or, when larger, the inputs of its planned runs at today's prices plus its owners' full wage before the margin cap, so a new or idle firm doesn't pay out its capital. It pays `firm.dividend_excess_share` (default 0.5) of the coin above that buffer to its owners each day, by share, whatever its margin. That draws only on savings above the target. A firm's starting capital is held out of the coin the excess is figured on, and released evenly over its first `firm.found_hold_days` (default 30) days: all of it is held on the first day and none after the days pass, so a founder's capital can't flow straight back to it as excess, and a firm that never makes money can pay it out and die. A founded firm's starting capital is its founding capital. A firm that starts in the world takes the tender it holds on its first day as its starting capital and starts the same hold. Still to come: keeping part of the excess as risk capital to expand lines or start new process lines, with a smaller dividend. Still to come: keeping part of the excess as risk capital to expand lines or start new process lines, with a smaller dividend.
  - Both values are config defaults for now. Later they follow the firm's personality.

> **Open question:** How does the player control their own owner pay?
> **Proposal:** The player sets their own wage multiple and profit share as sliders. The player's owner pop buys its own goods automatically, and the player doesn't manage its desires.

> **Open question:** When does a pop with coin start a new firm instead of living off it?
> **Proposal:** A pop with coin above a threshold has a daily chance to found a firm, weighted by its personality and by which goods are short in the market (high prices, unmet demand). Otherwise it spends down its savings on its own desires.

## Rival Firms

- There are a few rival firms in the market.
- Rivals have **personalities**, but not strict fixed ones. They are **dynamic**: they shift with what happens to them, and they can be **swayed diplomatically**.
- The player can:
  - **Drive them out of business** (outcompete, undercut, starve them of workers or inputs).
  - **Collude** with them (price fixing, splitting the market).
  - **Buy them out.**

> **Open question:** What are the personality traits?
> **Proposal:** A handful of sliders instead of fixed types, for example Aggression (undercutting, dumping), Caution (savings vs. expansion), Cooperativeness (open to collusion and deals), Scruples (willingness to do bad actor things), and Ambition (growth vs. steady profit). Events and the player's actions move the sliders. Diplomacy (spending Influence, making deals, threats) moves them deliberately.

## Buyouts

- When a firm is bought out, **its owner pop or pops get the money**.
- They can do what they like with it. They could live **idly wealthy** until the money runs out, or they could **start a new firm**.

> **Open question:** How is the buyout price set without a Stock Market?
> **Proposal:** A firm's owners will sell at a price based on its assets plus some multiple of recent profit, adjusted by personality and how desperate it is. A bought firm becomes a second branch of the buyer's firm.

## Going Out of Business

- A firm that goes out of business stops paying its owners. Whatever coin it has left goes to its owner pops.
- Like a buyout, the owners can live off it or start again.
- A firm goes out of business when it can't start one run of its first line: its purse can't buy what one run still needs. A worn capital good still runs, so it needs no purchase. A tool worn down to a trace counts as gone: the firm has to buy a whole new one, and dies only if its purse can't. Before this, a trace left a gap just under one tool, which rounded down to buying nothing, so the firm tester's Joinery died with 413 coin when its one starting tool wore to a trace on day 198.

> **Open question:** What happens to the failed firm's workers, stock and facilities?
> **Proposal:** Its workers are released back into the labor pool, and its stock and facilities are sold off into the market over a few days, with the proceeds going to the owner pops. Nothing is destroyed.

## Firm Budgeting

The existing firm budget (input cost, output value, sold value, owner pay) is the starting point. V1 adds player-facing spending categories on top of it.

- **Output follows demand.** A firm keeps an average of what it sold each day, each day moving it one part in `firm.demand_window_days` (default 3). Each line plans no more runs than cover that average plus `firm.demand_headroom` (default 0.10), the room it needs to grow into new demand, less the stock of that good it still holds spread over `firm.unsold_stock_days` (default 1), so unsold stock is sold down before more is made. A run counts for the units of the good its runs have been making, smoothed over `firm.demand_window_days`, not its recipe's amount, so a line missing an optional input plans more runs to cover the same sales. At 1 the whole stock comes off today's runs. A firm whose good had more sought than offered, and whose sales or the market value of its day's runs beat its input cost, rot, depreciation and owner wage, isn't held to that average, so it can grow toward the demand it can't yet meet, one run a day while each day pays. A run's output sells on a later market day, so a firm that just added a run sells yesterday's smaller output against today's larger cost; judging a short good by its runs' value keeps that lag from reading as a loss and holding the firm at its old size. Before this, the firm tester's Tool Shop sat at one or two runs (4–8 tools a day) through more than 100 days in a row of tool shortage, and the Joinery, last in the buying order, got no tools. A run is added only when growth looks safe, over averages that move one part in `firm.growth_window_days` (default 7) a day: the firm must have averaged sales of at least `firm.growth_sell_share` (default 0.9) of what it averaged making, so it sells what it makes before it makes more; a short good must have averaged at least one run's output, as its runs have been making it, in demand nobody met, so a one-day spike doesn't add a run; and the firm's purse must cover `firm.growth_runway_days` (default 10, 0 skips it) days of running at one more run, its inputs, the wear on its capital (its amount over its life in days) and its owner wage, so a firm doesn't grow on its last coin. Before this, a firm could add a run every day it was short, and in the firm tester the Brewery grew from 1 to 14 runs in 50 days on a demand surge, then sold a tenth of that and spent its coin on an owner wage set in the boom. A firm whose sales missed its input cost, rot and owner wage, and whose good buyers had enough of, gives up a run a day, working back toward breaking even. Whatever it plans, a firm never plans more runs than its purse can buy inputs for after keeping back `firm.wage_reserve_days` (default 1) days of its owner wage, so growth never leaves it unable to buy for its current runs. A firm never idles every line for lack of sales: when all its other lines would be under `firm.min_line_target` (default 1) runs, its first one runs that many. Lines idled for competing with subsistence stay idle.

---

# The Government

The local government is a player too, but not one you'd normally drive out or control. You cooperate with it or appease it, mostly through regular taxation.

## Personality

- The government has a personality, shaped mainly by its **government type** (monarchy, democracy, and so on) and the **mood of the people**.
- Firms, including you, can tug at it through **lobbying**. Lobbying money goes to the government's pops or its coffers.
- It wants to keep firms from **challenging** it if it can. If it has to, it is able to **overpower or undermine** a firm.
- It looks to keep **bad actors** out of the market. That can include you.

## Favor and Stability

Instead of a satisfaction meter fed by the player, the government tracks **favor** and **stability**. These take into account:

- How well you and the other firms behave.
- The wider mood of the pops.
- Its ability to meet its financial obligations. Since it can print (see Government Debt), this mostly means how much debt it carries and how fast it's growing.

> **Open question:** Is favor one number for the government overall, or one number per firm?
> **Proposal:** Favor is per firm (how the government sees each firm). Stability is one number for the government itself. Low favor brings audits, fines and pressure on that firm. Low stability makes the government unpredictable and raises the odds of a regime change.

## Treasury and Obligations

- The government's obligations are wages for its own pops, welfare, and upkeep on what it runs, such as trade facilities if it owns them.
- It pays them from its treasury, which is filled by taxes, tariffs, fees, fines and lobbying money.
- When the treasury runs short, it **deficit spends** by printing and tracks the debt (see Government Debt).

## Taxes and Tariffs

- Tax rates are **variable and set by the government**.
- What it sets them to is mostly a question of **government personality, inertia, and lobbying**.
- **Tariffs** on imports and exports are one of its levers. They widen the band around the External price.

> **Open question:** What gets taxed besides trade?
> **Proposal:** V1 starts with a profit tax on firms and a sales tax on market trades, plus tariffs. Pops aren't taxed directly in V1. Rates change slowly (inertia), so the player can plan around them.

## Regime Changes and Game Overs

- **Radical changes**, like monarchy to democracy, shake things up: personality, tax policy, and what counts as bad behavior can all shift.
- Some directions the government goes are **game overs** or **special ending effects**:
  - **A communist revolution.** Game over.
  - **Being nationalized.** Game over. There may be an escape hatch where you're put in charge of the business after nationalization. For now that escape hatch is just a **variant game over**.
  - **Being broken up.** Game over.
- **Corporate capture and nationalization are two sides of the same contest.** Firms push on the government, and the government pushes on the firms. If you win, you capture the government (a soft ending). If you lose, you get nationalized (a game over).

> **Open question:** How is the capture-versus-nationalization contest tracked?
> **Proposal:** One tug-of-war meter per firm. Influence, lobbying, the government's debt to and dependence on the firm, and Prestige push it toward capture. Low favor, bad actor flags, the firm being large or essential, and a strong, stable government push it toward nationalization. Each end is reached by holding past a threshold for some days, so neither happens in one bad tick.

> **Open question:** What triggers revolution and breakup, and how much warning does the player get?
> **Proposal:** Each one has a visible pressure meter. Revolution builds from pop anger and fear and low stability. Breakup builds from market dominance plus bad actor flags (especially collusion). Each meter shows warnings at set thresholds so the player can react before it's too late.

> **Open question:** What drives a regime change, and which government types are in V1?
> **Proposal:** V1 ships two or three types (for example monarchy, oligarchy, democracy). Regime change is a rare event triggered by very low stability combined with pop mood. Lobbying and Prestige can push it one way or the other.

---

# Bad Actors

The government watches for bad actors, and the player can be one. Bad actor behavior:

- **Price gouging.**
- **Collusion.**
- **Dumping.**
- **Not paying taxes** (tax evasion).
- **Aggressive activities**, like **corruption** or **hiring thugs**.

Some behaviors are **game settings**:

- **Hiring strike breakers.** On or off.
- **Reverse engineering competitor tech.** Three options:
  - **On.** Available, and treated as bad behavior.
  - **Off.** Not available.
  - **Patent law.** It starts out legal in practice, but the government can make it illegal. Once it's illegal, doing it is bad behavior.

> **Open question:** What makes the government outlaw reverse engineering under Patent law?
> **Proposal:** It's a policy the government can pass like a tax change, driven by personality, lobbying (firms with lots of tech will push for it), and how often reverse engineering has happened. It can be repealed the same way.

> **Open question:** How are these behaviors detected and measured?
> **Proposal:** Each behavior has a simple, readable test. Gouging is selling well above the import price during a shortage. Dumping is selling below cost (or below the export price) for days in a row to hurt rivals. Collusion is any collusion deal, with a chance of detection each day. Evasion, corruption and thugs are actions with a detection chance. Each detection lowers favor and can lead to fines, which go to the treasury.

---

# Prestige and Influence

These are **separate** resources.

- **Prestige** is broad and soft. It sways the masses. It affects pop mood toward your firm, how willing pops are to work for you and buy from you, and the government's view of you through the people.
- **Influence** is targeted and hard. It gives you the king's ear. It is spent on lobbying, swaying rivals diplomatically, and getting specific things from the government.

Both are bought with coin indirectly, and that coin pays someone (see Spending Pays Someone).

> **Open question:** How exactly are they earned and spent, and do they decay?
> **Proposal:** Prestige is earned through philanthropy, public works, good wages and good products, and lost through bad actor flags. Influence is earned through lobbying spend and favors done for the government. Both decay slowly so they need upkeep. Influence is spent as a currency on specific actions. Prestige is a level that gives passive effects.

---

# Technology

- V1 uses a **fixed tech tree**. A semi-random tree would be nice, but it isn't necessary for now.
- Tech is **per firm**. Each firm has its own set of known techs.
- A firm can get a tech by:
  - **Buying it** (from another firm).
  - **Researching it**, at a discount if it's already known somewhere. Research means hiring people to do it, so the cost goes to wages.
  - **Reverse engineering a competitor**, if the game setting allows it (see Bad Actors).
  - **Waiting for it to spread** naturally.
- **Structure:** a number of major branches that are mostly independent, so a firm can drive deep into one without serious investment in the others. There are enough crossovers that if you don't have them, they slow your progress down.
- **Intended balance:** a firm invests in 1 or 2 branches, and the rest spreads to it naturally.

> **Open question:** How does tech spread naturally?
> **Proposal:** Each tech known by at least one firm in the market (or by the outside world) has a daily chance to spread to firms that have its prerequisites. The chance grows with how many firms know it and how long it's been known. Crossover techs a firm is missing make research in that branch slower (a cost multiplier) instead of blocking it.

> **Open question:** What does "research at a discount" mean exactly?
> **Proposal:** Research cost falls the more firms already know the tech, and falls further when it's known in the External Market. Undiscovered techs cost full price.

> **Open question:** What do techs unlock in V1?
> **Proposal:** New processes and goods (as the existing `Technology` node already allows), better efficiency on existing processes, and some unlocks for actions (new market research tiers, trade facility upgrades, new kinds of philanthropy, lobbying options).

---

# Endings

There is **no strict win condition**. There are soft endings, which we can describe as "you could keep playing, but you probably won't really like it":

- **Prestige.**
- **Market dominance.**
- **Wealth level.**
- **Corporate capture of government.** The winning side of the contest whose losing side is nationalization.
- **Government monopoly charter.**
- Possibly a few others.

And game overs (see Government): communist revolution, nationalization (with a variant ending for being put in charge after), and being broken up.

**Bankruptcy** is likely the end of the game. A firm is bankrupt when it has no coin, can't pay wages for some number of days in a row, and has nothing left to sell.

Whether the player's owner pop can use its remaining wealth to start a new firm as an escape hatch is a **game setting**:

- **Restart allowed.** The owner pop's remaining savings can found a new firm, and play continues.
- **Off.** Bankruptcy is a game over.

> **Open question (Jeremy's choice):** Which is the default for the bankruptcy setting, and is it tied to difficulty?
> **Proposal:** Tie it to difficulty. Restart allowed on easy and normal, Off on hard, and either one in a custom game.

> **Open question:** What are the thresholds for each soft ending, and what happens when you hit one?
> **Proposal:** Each soft ending shows an ending screen with a summary, then offers to keep playing. Thresholds are set per difficulty. A few more candidates: "Beloved Patron" (top Prestige with high pop mood), "Last Firm Standing" (all rivals gone or bought out).

---

# Difficulty

The game should not be a grind, but it should have challenge and risk. Risk should come mostly from the market itself: price shocks from the External Market, bad harvests, a rival dumping goods, a government turn.

Difficulty levels change the starting conditions. Candidate knobs:

- Starting capital.
- Number and aggressiveness of rivals.
- Market size (number of pops).
- External price volatility.
- Tax harshness and the starting government type.
- Starting trade capacity and the mix of local and foreign traders.
- Starting government debt and interest rate.
- The bankruptcy setting (Restart allowed or Off).

> **Open question:** How many difficulty levels, and are the knobs exposed as a custom game?
> **Proposal:** Three presets (easy, normal, hard) plus a custom mode exposing the knobs.

---

# Carryover from Existing Code

What exists in the repo now (checked on the `EconCiv-3-The-Reckoning` branch at `21cd54f`, and `EconCiv-v4-for-realsies` at `ec51e6b`). Pop desires, AMV pricing and firm budgeting are the engine for V1. The player action layer, unlocks, rival AI and the government model are new.

## Carries Over (Reckoning branch)

- **Pops** (`pop.rs`, `household.rs`, `desire.rs`, `effects.rs`). Desires from platonic through demographic to the pop's own, households and growth, subsistence, sell offers, savings, consumption, decay, standard of living, planning. This is the customer and worker engine.
- **Sentiment** (`sentiment.rs`). The five-part pop mood (happiness, contentment, anger, fear, hope), which can be blended by population for the whole market. Feeds government favor, stability and revolution risk.
- **AMV pricing** (`market.rs`). Per-good AMV, updated at end of day from supply and demand in `Market::record_keeping`, with a `MIN_PRICE` floor. This becomes the local price step, and with a much smaller sensitivity, the External price step.
- **Currency handling** (`market.rs`, `config.rs`). The market already has a currency list, and payment uses currency goods in `CURRENCY_STEP` units. Coin as a good with a decay rate is how the optional coin decay can work.
- **Firms** (`firm.rs`). `Firm`, `ProductionLine`, `FirmBudget` (input cost, output value, sold value, wage, dividend, rot cost), production, sell offers, record keeping and planning. `Market::pay_owners` pays the owner wage and dividend (see Firm Ownership) from firm stock. That pays out of goods the firm actually has, so it already respects conservation.
- **Processes and goods** (`process.rs`, `good.rs`), and the data loaders and the `pop_tester` and `firm_tester` examples, which are a good base for headless V1 test runs. On quitting, the firm tester prints a work split: each pop's planned subsistence, craft and labor shares of its time, and the days it went full labor (no subsistence, no craft, some labor), to track step 3. Each firm in the firm tester starts with 1000 Duckats.
- **Tech node** (`tech.rs`). `Technology` already has a cost, parents, children, a tier, and unlocks for processes and goods. `techtree.rs` is an empty shell.

## Needs Rework

- **Labor and wages.** `workforce.rs` has a wage-row structure (workers, hours, a wage basket, profit share), but morning settlement isn't written. V1 needs labor hiring from pops working end to end.
- **Owner pay.** `Market::pay_owners` already pays pops who own firms, which matches V1. It needs to cover the player's owner pop and buyout payouts.
- **Government.** `nation.rs` has a `Nation` with empty early and late market day hooks. The government's treasury, debt and printing, taxes and tariffs, welfare, favor, stability and personality are all new.
- **Founding.** The current founding code (pops starting new pops and firms) is too involved for V1. A simpler version is in V1 scope so pops with coin can start firms, for turnover and new industries.
- **Pop savings.** The savings requirements of new pops from older versions come back, so idly wealthy pops draw down slowly.
- **Migration.** It comes back, but reworked to be more abstract (see Migration).

## Doesn't Carry Over (for V1)

- **Regions, tiles, map, units, player resources, institutions.** These belong to later versions.

## New for V1

- The **External Market**, trade facilities, longshoremen and traders (local and foreign), transport and tariffs.
- The **money ledger** and invariant check, including border flows and government debt.
- The **player action layer**: orders, the action queue, pause and speed.
- **Unlocks**: the tech tree and its spread.
- **Rival AI** with dynamic personalities and diplomacy.
- **The government model**: personality, taxes, favor, stability, bad actor detection, regime change, game overs.
- **Prestige and Influence.**
- **Market research.**
- A **seeded random number generator**, so runs with the same seed can be repeated for testing.

## Branch State to Keep in Mind

- `EconCiv-3-The-Reckoning` is still being reworked (`21cd54f`, "back to AMV"), so the exact pieces may change.
- `EconCiv-v4-for-realsies` branched from `0f58fde`, before most of the Reckoning work, and doesn't compile as of the V4 review (`src/game.rs` declares modules whose files were deleted).

V1 starts on its own branch, `EconCiv-V1-Market-Game`, taken from the Reckoning tip, because that tip has the working pop, AMV and firm code. Only what V1 uses is kept. The V3 founding, migration, map and multi-market code is removed from the V1 branch rather than flagged, so its assumptions don't carry into the new build. It stays in git history, and the simpler V1 versions are written fresh.

---

# Day Tick Order (V1)

A proposal, built from the V3 and refined V4 orders, cut down to what V1 needs.

1. **Start of day.** Time is generated. External prices take their random step.
2. **Player and AI actions.** Orders queued by the player apply. Rival firms, owner pops and the government make their decisions (hiring, pricing, deals, lobbying, tax and tariff changes, founding new firms).
3. **Labor.** Firms, traders and the government hire for the day, including longshoremen and crews. Pops pick jobs.
4. **Reservations and offers.** Each actor holds back goods it doesn't want to sell and posts sell offers.
5. **Market day.** Trading at today's fixed prices.
6. **External trade.** Traders act on price gaps outside the band, up to today's trade capacity (set by staffed longshoremen and maintained facilities). They pay transport and tariffs. Coin paid to or from foreign traders and crews is recorded as a border flow.
7. **Production.** Firm production, pop subsistence. Minting if the run has it.
8. **Wages, ownership and transfers.** Wages, owner payouts, philanthropy, welfare. Payments to foreign crews are recorded as border flows.
9. **Consumption.** Pops satisfy desires.
10. **Taxes and fees.** The government collects taxes, fines and fees. (Tariffs were collected in step 6.)
11. **Government obligations.** The government pays its own wages, welfare and upkeep. It pays interest on its debt first, to its foreign holders, as a border outflow. If the treasury is short, it prints the difference and its debt goes up. If it has a surplus and its personality wants to, it pays down debt, also as a border outflow.
12. **Pop mood.** Sentiments update, including anger from inflation on poor and fixed-income pops.
13. **Government update.** Favor, stability (including debt-to-GDP and any budget crisis from interest), bad actor detection, policy changes such as Patent law, pressure meters for game overs and the capture-versus-nationalization contest, regime change check.
14. **Growth and migration.** Births and deaths. Migration pressure updates and any arriving or leaving batches move, with their coin recorded as border flows.
15. **Decay.** Goods, desires, and coin decay (if on).
16. **Tech spread.** Daily spread rolls.
17. **Record keeping.** Firm books, the money ledger and both invariant checks, market research data.
18. **End-of-day prices.** Local AMV step, External price step.
19. **Endings check.** Soft endings and game overs.

> **Open question:** Are wages paid before or after the market day? Paying before means pops can spend today's wages today.
> **Proposal:** Pay wages for yesterday's work at the start of the next day (before the market day), so pops always have income to spend and firms have a day of float. Then step 8 only covers owner payouts, philanthropy and welfare.

---

# Suggested V1 Scope

- **One market.**
- **One currency** (Duckats). Grain and every other good are ordinary goods, not tender.
- **A handful of goods**, for example: grain, bread, wood, tools, cloth, and labor. Enough for at least one raw input → finished good chain and one tool good that improves production.
- **2 or 3 rival firms**, plus the **government**. Every firm has an owner pop.
- One External Market with prices for every good.
- **One trade facility** (a dock), staffed by local longshoremen, with a few foreign traders at the start and the option for local ones.
- Government deficit printing and debt tracking, with debt-to-GDP, interest and inflation effects. No bond market.
- Simple firm founding.
- Simple abstract migration.
- A small tech tree: 3 or 4 branches, a few techs each, with a couple of crossovers.
- Two or three government types.
- A headless mode first (run N days from a seed and print the ledger), then the UI.

> **Open question:** What is the UI for V1: terminal, or a graphics front end?
> **Proposal:** Headless and test-driven first. Then a simple terminal UI (like the existing tester examples) to make it playable. A proper front end comes once the game loop is fun.

---

# Build Order and Test Milestones

Each step should pass its milestone before moving on.

1. **Ledger and invariant.** Track all coin and every flow. *Milestone:* a test that sums all coin daily passes over 1000 days.
2. **Pops and one firm with an owner pop, closed market.** No trade, no government, no migration. *Milestone:* total coin never changes. Owner payouts reach the owner pop. Prices settle over 1000 days with a seed.
3. **Labor.** Firms hire pops for wages. *Milestone:* wages are the main pop income, measured as wages over half of pop income across the last 100 days of the firm tester. Pop income there is wages, other sales, coin made, owner pay and subsistence valued at market prices. A test shows a labor shortage stops production when demand for workers exceeds pops.
4. **External Market, trade facility, longshoremen and traders.** *Milestone:* coin changes only by border flows. A test pushes local prices up and down and they return to the band. External prices move about 1000 times slower than local ones under the same trade. A test with too few longshoremen shows trade capped by capacity. Foreign crew wages show up as border outflows.
5. **Coin decay and minting** as settings. *Milestone:* the invariant holds with each on and off.
6. **Rival firms with simple AI, buyouts and failures.** *Milestone:* 2 or 3 rivals over 1000 days don't all go bankrupt or all take over. The market doesn't collapse. A buyout and a failure both pay the owner pops, and no coin is lost. Idly wealthy owner pops spend down their savings over time instead of holding them.
7. **Simple firm founding.** *Milestone:* a market that loses a firm gets a new one within some number of days when demand is there. Over a long run, firms turn over and new industries appear.
8. **Government: treasury, taxes, tariffs, welfare, debt and printing.** *Milestone:* the debt equation holds every day. On normal difficulty the debt-to-GDP ratio stays bounded over 1000 days. A forced-deficit test shows prices rise, poor and fixed-income pops get angrier, and some of the new coin leaks out through imports. A runaway-debt test shows interest eating the budget and triggering the crash signal, and a test that cuts the debt shows stability recovering.
9. **Abstract migration.** *Milestone:* better wages and mood pull pops in slowly, worse ones push them out, and migrant coin balances in the ledger.
10. **Player action layer.** Orders, pause, speed. *Milestone:* a scripted player can run a full game from the command line.
11. **Tech tree, research and spread.** *Milestone:* a firm that never researches still picks up most techs over a long run. A firm that focuses gets deep in one branch first. Research spending shows up as wages.
12. **Prestige, Influence, lobbying, diplomacy.** *Milestone:* lobbying moves tax rates and Patent law. Diplomacy moves a rival's personality. Lobbying money lands in the treasury or with government pops.
13. **Favor, stability, bad actors, game overs, soft endings.** *Milestone:* scripted bad actor runs trigger the right game over. A scripted Influence-heavy run reaches capture, and a scripted bad actor run reaches nationalization. A well-behaved run reaches no game over in N days.
14. **Market research and the pop sample.** *Milestone:* the player can only see what they've paid for.
15. **Difficulty presets and balance passes.**
16. **UI.**

---

# Roadmap

V1 is the first layer. Each later version is its own smaller game that builds on the last. The exact order past V2 is a proposal.

- **V2: Money.** Alternative and competing monies. Loans and credit. A bond market and true government lending (interest can then go to bondholders inside the market). Fuller central bank policy. Default and bankruptcy rules.
- **V3: Ownership.** The Stock Market for shares and plots (from V4), pop classes (Landowner, Business Owner, Worker, Institutionalist, Governmental), rent, shared and traded ownership of firms, and the V4 firm ownership tree and budgeting (dividend plus a savings target).
- **V4: Many markets.** Multiple markets and regions, the tiered tile/region/global markets from the V4 draft, friction and transport between markets, full migration between them, and the External Market becoming real neighbors.
- **V5: Institutions and nations.** Institutions and their spread, nations, fuller government finance, and the player shifting from a firm to a nation.
- **V6: The civilization layer.** The map, units, player resources (unity, development, legitimacy, authority, faith), and the full civilization-scale market game.

> **Open question:** Is the roadmap order right? In particular, should Ownership (pop classes, Stock Market) come before Money?
> **Proposal:** Keep Money first, because the money rules are the core of V1 and loans and other monies extend them most directly.

The V4 draft and its review (`Design_V4.md` on `EconCiv-v4-for-realsies`) stay as the reference for the later layers.

---

# Glossary

- **AMV (Abstract Market Value).** A good's market price, moved each day by supply and demand.
- **Aggregate demand.** What the market as a whole wants to buy, shown without detail about individual pops.
- **Bad actor.** A firm the government flags for behavior it wants out of the market.
- **Band.** The range around an External price, set by transport and tariffs, inside which local prices move freely.
- **Border flow.** Coin crossing the market's border: exports, imports, payments to or from foreign actors (including the government's interest and debt repayments), and migrant coin.
- **Coin.** The single V1 currency, the Duckat.
- **Cantillon effect.** The first receivers of new money get its full value before prices rise, which is effectively a wealth transfer to them.
- **Debt (government).** The government's negative treasury balance, created by deficit printing. In V1 it is always held abroad.
- **Decay (coin).** The optional, tunable daily loss of coin.
- **Debt-to-GDP.** The government's debt compared to the market's yearly output. The higher it is, the less stable the government.
- **Deficit printing.** The government printing coin to cover spending beyond its treasury, and adding it to its debt.
- **External Market.** The rest of the world: effectively infinite supply and demand, slowly moving prices with random fluctuation.
- **Favor.** How the government sees a firm.
- **Firm.** A business that buys, produces, and sells. The player is one.
- **Influence.** Targeted, hard power over specific people, especially the government. "The king's ear."
- **Longshoremen.** Local pops hired to load and unload at trade facilities. Always needed for trade.
- **Market research.** Paying pops to give you a better look at the pops.
- **Minting.** Making new coin, available only in some runs.
- **Owner pop.** A pop that owns a firm and receives dividends from its profits. The player is technically one.
- **Patent law.** A reverse engineering setting where it starts out legal in practice and the government can make it illegal.
- **Philanthropy.** Giving coin or goods to pops, to stabilize the market and build Prestige.
- **Pop.** A group of people in the market who buy goods, work for firms, own firms, and have a mood.
- **Prestige.** Broad, soft standing with the masses.
- **Soft ending.** A non-strict win: "you could keep playing, but you probably won't really like it."
- **Stability.** How secure the government is.
- **Tariff.** A government charge on goods crossing the market's border.
- **Tick.** One day.
- **Trade capacity.** How much can be shipped in and out per day, set by staffing and maintaining trade facilities.
- **Trader.** A ship (or other carrier) that buys and sells across the border. It can be locally or foreign run, with a local or foreign crew.

---

# Open Questions (Summary)

1. Can the player queue or issue orders while paused, and do orders apply at the next tick or immediately?
2. What does "1000 times slower" mean in mechanical terms?
3. How are trade capacity, transport cost and the tariff band calculated?
4. Who runs the traders at the start, and how much of the trade is local versus foreign?
5. How are GDP, the interest rate and the crash consequences worked out?
6. Does the government ever pay down the principal?
7. Do non-coin goods follow the same conservation rule?
8. What exactly does market research reveal, and how long does it last?
9. Is the random sample free and automatic, or an action the player takes?
10. How are wages set?
11. How does the abstract migration work?
12. How does the player control their own owner pay?
13. When does a pop with coin start a new firm instead of living off it?
14. What are the personality traits?
15. How is the buyout price set without a Stock Market?
16. What happens to the failed firm's workers, stock and facilities?
17. Is favor one number for the government overall, or one number per firm?
18. What gets taxed besides trade?
19. How is the capture-versus-nationalization contest tracked?
20. What triggers revolution and breakup, and how much warning does the player get?
21. What drives a regime change, and which government types are in V1?
22. What makes the government outlaw reverse engineering under Patent law?
23. How are these behaviors detected and measured?
24. How exactly are they earned and spent, and do they decay?
25. How does tech spread naturally?
26. What does "research at a discount" mean exactly?
27. What do techs unlock in V1?
28. Which is the default for the bankruptcy setting, and is it tied to difficulty?
29. What are the thresholds for each soft ending, and what happens when you hit one?
30. How many difficulty levels, and are the knobs exposed as a custom game?
31. Are wages paid before or after the market day? Paying before means pops can spend today's wages today.
32. What is the UI for V1: terminal, or a graphics front end?
33. Is the roadmap order right? In particular, should Ownership (pop classes, Stock Market) come before Money?
