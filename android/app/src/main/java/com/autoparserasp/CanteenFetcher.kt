package com.autoparserasp

import android.content.Context
import android.util.Xml
import org.json.JSONArray
import org.json.JSONObject
import org.xmlpull.v1.XmlPullParser
import java.io.ByteArrayInputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.Calendar
import java.util.Locale
import java.util.TreeMap
import java.util.zip.ZipInputStream

object CanteenFetcher {
    private const val SITE_BASE_URL = "https://s2dov.edusite.ru"
    private const val CANTEEN_HOURS = "Пн–Пт 9:00–14:00"
    private const val DAILY_CACHE_TTL_MS = 6L * 3600L * 1000L
    private const val CACHE_TTL_MS = 7L * 24L * 3600L * 1000L
    private const val MAX_DOWNLOAD_BYTES = 5 * 1024 * 1024
    private const val MAX_XML_BYTES = 10 * 1024 * 1024

    fun fetchForDate(
        context: Context,
        dateIso: String,
        forceRefresh: Boolean = false
    ): CanteenMenuData {
        val cal = parseIsoDate(dateIso) ?: todayCalendar()
        val iso = formatIso(cal)
        val formatted = formatRu(cal)
        val weekdayRu = weekdayNameRu(cal.get(Calendar.DAY_OF_WEEK))

        if (isWeekend(cal)) {
            return CanteenMenuData(
                dateIso = iso,
                dateFormatted = formatted,
                weekdayRu = weekdayRu,
                sourceType = "weekend",
                sourceBadge = "Выходной",
                sourceDetail = "В выходные школьная столовая не работает",
                schoolHours = CANTEEN_HOURS,
                totalWeightG = 0,
                totalKcal = 0f,
                totalPriceRub = 0f,
                fromCache = false,
                dishes = emptyList()
            )
        }

        val cacheDir = File(context.filesDir, "canteen_cache").apply { mkdirs() }
        val dailyFile = File(cacheDir, "$iso-sm.xlsx")
        val dailyUrl = "$SITE_BASE_URL/food/$iso-sm.xlsx"

        // 1) Daily cache first when not forcing refresh and still fresh (6h TTL)
        val dailyFresh = !forceRefresh && dailyFile.exists() && dailyFile.length() > 200L &&
            (System.currentTimeMillis() - dailyFile.lastModified()) < DAILY_CACHE_TTL_MS
        if (dailyFresh) {
            try {
                val dishes = parseDailyMenuXlsx(dailyFile.readBytes())
                if (dishes.isNotEmpty()) {
                    return buildMenu(
                        iso, formatted, weekdayRu, "exact", "С сайта",
                        "Официальное меню дня с s2dov.edusite.ru", dishes, true
                    )
                }
            } catch (_: Exception) {
            }
        }

        // 2) Try downloading exact daily menu (atomic write)
        val dailyBytes = downloadBytes(dailyUrl)
        if (dailyBytes != null && dailyBytes.size > 200) {
            try {
                val dishes = parseDailyMenuXlsx(dailyBytes)
                if (dishes.isNotEmpty()) {
                    writeFileAtomic(dailyFile, dailyBytes)
                    return buildMenu(
                        iso, formatted, weekdayRu, "exact", "С сайта",
                        "Официальное меню дня с s2dov.edusite.ru", dishes, false
                    )
                }
            } catch (_: Exception) {
            }
        } else if (dailyFile.exists() && dailyFile.length() > 200L) {
            try {
                val dishes = parseDailyMenuXlsx(dailyFile.readBytes())
                if (dishes.isNotEmpty()) {
                    return buildMenu(
                        iso, formatted, weekdayRu, "exact", "С сайта",
                        "Официальное меню дня с s2dov.edusite.ru", dishes, true
                    )
                }
            } catch (_: Exception) {
            }
        }

        // 3) Predictor fallback: kpYYYY.xlsx + tmYYYY-sm.xlsx (fallback to 2026)
        val year = cal.get(Calendar.YEAR)
        val years = if (year > 2026) listOf(year, 2026) else listOf(year)
        var lastErr = "Нет доступа к s2dov.edusite.ru"

        for (y in years) {
            val kp = fetchCached(
                "$SITE_BASE_URL/food/kp$y.xlsx",
                File(cacheDir, "kp$y.xlsx"),
                forceRefresh
            )
            val tm = fetchCached(
                "$SITE_BASE_URL/food/tm$y-sm.xlsx",
                File(cacheDir, "tm$y-sm.xlsx"),
                forceRefresh
            )
            if (kp != null && tm != null) {
                try {
                    val calendarMap = parseKpCalendarXlsx(kp.first)
                    val pred = predictCycleDay(iso, calendarMap)
                    if (pred == null) {
                        lastErr = "Не удалось определить день цикла"
                        continue
                    }
                    if (pred.first == -1) {
                        return CanteenMenuData(
                            dateIso = iso,
                            dateFormatted = formatted,
                            weekdayRu = weekdayRu,
                            sourceType = "holiday",
                            sourceBadge = "Каникулы",
                            sourceDetail = "В календаре питания нет дня — вероятно, каникулы или праздник",
                            schoolHours = CANTEEN_HOURS,
                            totalWeightG = 0,
                            totalKcal = 0f,
                            totalPriceRub = 0f,
                            fromCache = kp.second || tm.second,
                            dishes = emptyList()
                        )
                    }
                    val cycleDay = pred.first
                    val extrapolated = pred.second
                    val typical = parseTypicalMenuXlsx(tm.first)
                    val dishes = typical[cycleDay].orEmpty()
                    if (dishes.isNotEmpty()) {
                        val cached = kp.second || tm.second
                        val star = if (extrapolated) "*" else ""
                        val badge = "Прогноз$star • Д$cycleDay/10"
                        val detail = if (extrapolated) {
                            "Экстраполяция 10-дневного цикла по будням (день $cycleDay из 10)"
                        } else {
                            "По календарю kp$y и типовому меню (день $cycleDay из 10)"
                        }
                        return buildMenu(
                            iso, formatted, weekdayRu, "predicted", badge, detail, dishes, cached
                        )
                    }
                } catch (e: Exception) {
                    lastErr = e.message ?: lastErr
                }
            }
        }

        return CanteenMenuData(
            dateIso = iso,
            dateFormatted = formatted,
            weekdayRu = weekdayRu,
            sourceType = "unavailable",
            sourceBadge = "Нет сети",
            sourceDetail = lastErr,
            schoolHours = CANTEEN_HOURS,
            totalWeightG = 0,
            totalKcal = 0f,
            totalPriceRub = 0f,
            fromCache = false,
            dishes = emptyList()
        )
    }

    fun todayIso(): String = formatIso(todayCalendar())

    fun nextSchoolDayIso(): String {
        val c = todayCalendar()
        c.add(Calendar.DAY_OF_MONTH, 1)
        while (isWeekend(c)) {
            c.add(Calendar.DAY_OF_MONTH, 1)
        }
        return formatIso(c)
    }

    fun parseFlexibleDateToIso(raw: String?): String? {
        if (raw.isNullOrBlank()) return null
        val s = raw.trim()
        val isoRegex = Regex("""^(\d{4})-(\d{2})-(\d{2})$""")
        isoRegex.matchEntire(s)?.let {
            val cand = "${it.groupValues[1]}-${it.groupValues[2]}-${it.groupValues[3]}"
            return parseIsoDate(cand)?.let { cal -> formatIso(cal) }
        }
        val ruRegex = Regex("""^(\d{2})[./](\d{2})[./](\d{2,4})$""")
        ruRegex.matchEntire(s)?.let {
            val y = if (it.groupValues[3].length == 2) "20${it.groupValues[3]}" else it.groupValues[3]
            val cand = "$y-${it.groupValues[2]}-${it.groupValues[1]}"
            return parseIsoDate(cand)?.let { cal -> formatIso(cal) }
        }
        return null
    }

    private fun buildMenu(
        dateIso: String,
        dateFormatted: String,
        weekdayRu: String,
        sourceType: String,
        sourceBadge: String,
        sourceDetail: String,
        dishes: List<CanteenDishItem>,
        fromCache: Boolean
    ): CanteenMenuData {
        val totalW = dishes.sumOf { it.weightG ?: 0 }
        val totalK = dishes.mapNotNull { it.kcal }.sum()
        val totalP = dishes.mapNotNull { it.priceRub }.sum()
        return CanteenMenuData(
            dateIso = dateIso,
            dateFormatted = dateFormatted,
            weekdayRu = weekdayRu,
            sourceType = sourceType,
            sourceBadge = sourceBadge,
            sourceDetail = sourceDetail,
            schoolHours = CANTEEN_HOURS,
            totalWeightG = totalW,
            totalKcal = totalK,
            totalPriceRub = totalP,
            fromCache = fromCache,
            dishes = dishes
        )
    }

    private fun writeFileAtomic(file: File, bytes: ByteArray) {
        val tmp = File(file.parentFile, "${file.name}.tmp")
        tmp.writeBytes(bytes)
        if (!tmp.renameTo(file)) {
            file.delete()
            if (!tmp.renameTo(file)) {
                tmp.delete()
            }
        }
    }

    private fun fetchCached(url: String, file: File, forceRefresh: Boolean): Pair<ByteArray, Boolean>? {
        val fresh = !forceRefresh && file.exists() && file.length() > 200L &&
            (System.currentTimeMillis() - file.lastModified()) < CACHE_TTL_MS
        if (fresh) {
            return try {
                file.readBytes() to true
            } catch (_: Exception) {
                null
            }
        }
        val downloaded = downloadBytes(url)
        if (downloaded != null && downloaded.size > 200) {
            return try {
                writeFileAtomic(file, downloaded)
                downloaded to false
            } catch (_: Exception) {
                downloaded to false
            }
        }
        if (file.exists() && file.length() > 200L) {
            return try {
                file.readBytes() to true
            } catch (_: Exception) {
                null
            }
        }
        return null
    }

    private fun readStreamLimited(stream: java.io.InputStream, maxBytes: Int): ByteArray? {
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (true) {
            val n = stream.read(buf)
            if (n <= 0) break
            total += n
            if (total > maxBytes) return null
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }

    private fun downloadBytes(urlStr: String): ByteArray? {
        var conn: HttpURLConnection? = null
        return try {
            conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
                connectTimeout = 8000
                readTimeout = 8000
                instanceFollowRedirects = true
                requestMethod = "GET"
            }
            if (conn.responseCode in 200..299) {
                if (conn.contentLengthLong > MAX_DOWNLOAD_BYTES.toLong()) return null
                conn.inputStream.use { readStreamLimited(it, MAX_DOWNLOAD_BYTES) }
            } else {
                null
            }
        } catch (_: Exception) {
            null
        } finally {
            conn?.disconnect()
        }
    }

    private fun readXlsxSheet1(bytes: ByteArray): List<Pair<Int, Map<String, String>>> {
        var sharedXml: ByteArray? = null
        var sheetXml: ByteArray? = null

        ZipInputStream(ByteArrayInputStream(bytes)).use { zip ->
            var entry = zip.nextEntry
            while (entry != null) {
                val low = entry.name.lowercase(Locale.US)
                if (low == "xl/sharedstrings.xml") {
                    sharedXml = readStreamLimited(zip, MAX_XML_BYTES) ?: return emptyList()
                } else if (low == "xl/worksheets/sheet1.xml" ||
                    (sheetXml == null && low.startsWith("xl/worksheets/sheet") && low.endsWith(".xml"))
                ) {
                    sheetXml = readStreamLimited(zip, MAX_XML_BYTES) ?: return emptyList()
                }
                zip.closeEntry()
                entry = zip.nextEntry
            }
        }

        val shared = sharedXml?.let { parseSharedStrings(it) } ?: emptyList()
        val sheet = sheetXml ?: return emptyList()
        return parseSheetRows(sheet, shared)
    }

    private fun parseSharedStrings(xmlBytes: ByteArray): List<String> {
        val out = mutableListOf<String>()
        val parser = Xml.newPullParser()
        parser.setInput(ByteArrayInputStream(xmlBytes), "UTF-8")
        var inSi = false
        var inT = false
        val sb = StringBuilder()

        var event = parser.eventType
        while (event != XmlPullParser.END_DOCUMENT) {
            when (event) {
                XmlPullParser.START_TAG -> when (parser.name) {
                    "si" -> {
                        inSi = true
                        sb.clear()
                    }
                    "t" -> if (inSi) inT = true
                }
                XmlPullParser.TEXT -> if (inSi && inT) sb.append(parser.text)
                XmlPullParser.END_TAG -> when (parser.name) {
                    "t" -> inT = false
                    "si" -> {
                        inSi = false
                        out.add(sb.toString())
                    }
                }
            }
            event = parser.next()
        }
        return out
    }

    private fun parseSheetRows(
        xmlBytes: ByteArray,
        shared: List<String>
    ): List<Pair<Int, Map<String, String>>> {
        val rows = mutableListOf<Pair<Int, Map<String, String>>>()
        val parser = Xml.newPullParser()
        parser.setInput(ByteArrayInputStream(xmlBytes), "UTF-8")

        var rowNum = 0
        var cells = mutableMapOf<String, String>()
        var cellCol = ""
        var cellType = ""
        var inVal = false
        var inT = false
        val sb = StringBuilder()

        var event = parser.eventType
        while (event != XmlPullParser.END_DOCUMENT) {
            when (event) {
                XmlPullParser.START_TAG -> when (parser.name) {
                    "row" -> {
                        rowNum = parser.getAttributeValue(null, "r")?.toIntOrNull() ?: 0
                        cells = mutableMapOf()
                    }
                    "c" -> {
                        val ref = parser.getAttributeValue(null, "r").orEmpty()
                        cellCol = ref.takeWhile { it.isLetter() }
                        cellType = parser.getAttributeValue(null, "t").orEmpty()
                        sb.clear()
                    }
                    "v" -> inVal = true
                    "t" -> if (cellType == "inlineStr") inT = true
                }
                XmlPullParser.TEXT -> if (inVal || inT) sb.append(parser.text)
                XmlPullParser.END_TAG -> when (parser.name) {
                    "v" -> inVal = false
                    "t" -> inT = false
                    "c" -> {
                        val raw = sb.toString().trim()
                        val value = if (cellType == "s") {
                            raw.toIntOrNull()?.let { shared.getOrNull(it) }.orEmpty()
                        } else {
                            raw
                        }.trim()
                        if (cellCol.isNotEmpty() && value.isNotEmpty()) {
                            cells[cellCol] = value
                        }
                        cellCol = ""
                        cellType = ""
                    }
                    "row" -> if (rowNum > 0 && cells.isNotEmpty()) {
                        rows.add(rowNum to cells)
                    }
                }
            }
            event = parser.next()
        }
        return rows
    }

    private fun parseDailyMenuXlsx(bytes: ByteArray): List<CanteenDishItem> {
        val rows = readXlsxSheet1(bytes)
        val dishes = mutableListOf<CanteenDishItem>()
        var curMeal = "Завтрак"
        var curSection = ""

        for ((rowNum, cells) in rows) {
            if (rowNum <= 3) continue
            val colA = cells["A"].orEmpty()
            val colB = cells["B"].orEmpty()
            val colD = cells["D"].orEmpty()

            if (colA.isNotEmpty()) {
                val low = colA.lowercase(Locale.ROOT)
                if (low.contains("итого") || low.contains("среднее")) continue
                curMeal = colA
            }
            if (colB.isNotEmpty()) {
                if (colB.equals("итого", ignoreCase = true)) continue
                curSection = colB
            }
            val name = normalizeDishName(colD)
            if (name.isEmpty() || name.equals("блюдо", true) || name.equals("итого", true)) {
                continue
            }
            dishes.add(
                CanteenDishItem(
                    meal = curMeal,
                    section = curSection,
                    name = name,
                    weightG = parseNum(cells["E"])?.let { kotlin.math.round(it).toInt() },
                    priceRub = parseNum(cells["F"]),
                    kcal = parseNum(cells["G"])
                )
            )
        }
        return dishes
    }

    private fun parseKpCalendarXlsx(bytes: ByteArray): TreeMap<String, Int> {
        val rows = readXlsxSheet1(bytes)
        var year = 2026
        val colToDay = mutableMapOf<String, Int>()
        val map = TreeMap<String, Int>()

        for ((rowNum, cells) in rows) {
            if (rowNum == 1) {
                parseNum(cells["AD"])?.toInt()?.let { if (it in 2020..2100) year = it }
            } else if (rowNum == 3) {
                for ((col, v) in cells) {
                    if (col == "A") continue
                    parseNum(v)?.toInt()?.let { if (it in 1..31) colToDay[col] = it }
                }
            }
        }
        for ((rowNum, cells) in rows) {
            if (rowNum !in 4..15) continue
            val month = parseNum(cells["A"])?.toInt() ?: continue
            if (month !in 1..12) continue
            for ((col, v) in cells) {
                if (col == "A") continue
                val day = colToDay[col] ?: continue
                val cycle = parseNum(v)?.toInt() ?: continue
                if (cycle in 1..10) {
                    val key = String.format(Locale.US, "%04d-%02d-%02d", year, month, day)
                    map[key] = cycle
                }
            }
        }
        return map
    }

    private fun parseTypicalMenuXlsx(bytes: ByteArray): Map<Int, List<CanteenDishItem>> {
        val rows = readXlsxSheet1(bytes)
        val byDay = mutableMapOf<Int, MutableList<CanteenDishItem>>()
        var curWeek = 0
        var curDow = 0
        var curMeal = "Завтрак"
        var curSection = ""

        for ((rowNum, cells) in rows) {
            if (rowNum <= 5) continue
            parseNum(cells["A"])?.toInt()?.let { if (it in 1..2) curWeek = it }
            parseNum(cells["B"])?.toInt()?.let { if (it in 1..5) curDow = it }
            val colC = cells["C"].orEmpty()
            val colD = cells["D"].orEmpty()
            if (colC.isNotEmpty()) {
                val low = colC.lowercase(Locale.ROOT)
                if (low.contains("итого") || low.contains("среднее")) continue
                curMeal = colC
            }
            if (colD.isNotEmpty()) {
                if (colD.lowercase(Locale.ROOT).contains("итого")) continue
                curSection = colD
            }
            if (curWeek == 0 || curDow == 0) continue
            val name = normalizeDishName(cells["E"].orEmpty())
            if (name.isEmpty() || name.equals("итого", true)) continue
            val cycleDay = (curWeek - 1) * 5 + curDow
            byDay.getOrPut(cycleDay) { mutableListOf() }.add(
                CanteenDishItem(
                    meal = curMeal,
                    section = curSection,
                    name = name,
                    weightG = parseNum(cells["F"])?.let { kotlin.math.round(it).toInt() },
                    priceRub = parseNum(cells["L"]),
                    kcal = parseNum(cells["J"])
                )
            )
        }
        return byDay
    }

    private fun predictCycleDay(dateIso: String, cal: TreeMap<String, Int>): Pair<Int, Boolean>? {
        cal[dateIso]?.let { return it to false }
        if (cal.isEmpty()) return null
        val firstKey = cal.firstKey()
        val lastKey = cal.lastKey()
        if (dateIso > firstKey && dateIso < lastKey) {
            return -1 to false // Holiday / vacation
        }
        val targetCal = parseIsoDate(dateIso) ?: return null
        return if (dateIso > lastKey) {
            val baseCal = parseIsoDate(lastKey) ?: return null
            val lastCycle = cal[lastKey] ?: 1
            val diff = countWeekdaysBetween(baseCal, targetCal)
            val idx = ((lastCycle - 1 + diff) % 10 + 10) % 10
            (idx + 1) to true
        } else {
            val baseCal = parseIsoDate(firstKey) ?: return null
            val firstCycle = cal[firstKey] ?: 1
            val diff = countWeekdaysBetween(targetCal, baseCal)
            val idx = ((firstCycle - 1 - diff) % 10 + 10) % 10
            (idx + 1) to true
        }
    }

    private fun countWeekdaysBetween(from: Calendar, to: Calendar): Int {
        val c = from.clone() as Calendar
        var count = 0
        while (c.before(to)) {
            c.add(Calendar.DAY_OF_MONTH, 1)
            if (!isWeekend(c)) count++
        }
        return count
    }

    private fun normalizeDishName(raw: String): String {
        return raw.trim().replace(Regex("\\s+"), " ").replace("нарезкке", "нарезке")
    }

    private fun parseNum(raw: String?): Float? {
        if (raw.isNullOrBlank()) return null
        val cleaned = raw
            .replace("\u00A0", "")
            .replace("\u202F", "")
            .replace(Regex("\\s+"), "")
            .replace(',', '.')
        return cleaned.toFloatOrNull()?.takeIf { it.isFinite() }
    }

    private fun todayCalendar(): Calendar {
        return Calendar.getInstance().apply {
            set(Calendar.HOUR_OF_DAY, 12)
            set(Calendar.MINUTE, 0)
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
        }
    }

    private fun parseIsoDate(iso: String): Calendar? {
        val parts = iso.split("-")
        if (parts.size != 3) return null
        val y = parts[0].toIntOrNull() ?: return null
        val m = parts[1].toIntOrNull() ?: return null
        val d = parts[2].toIntOrNull() ?: return null
        if (y !in 2000..2100 || m !in 1..12 || d !in 1..31) return null
        return try {
            Calendar.getInstance().apply {
                isLenient = false
                clear()
                set(y, m - 1, d, 12, 0, 0)
                timeInMillis // force strict validation
            }
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    private fun formatIso(c: Calendar): String = String.format(
        Locale.US, "%04d-%02d-%02d",
        c.get(Calendar.YEAR), c.get(Calendar.MONTH) + 1, c.get(Calendar.DAY_OF_MONTH)
    )

    private fun formatRu(c: Calendar): String = String.format(
        Locale.US, "%02d.%02d.%04d",
        c.get(Calendar.DAY_OF_MONTH), c.get(Calendar.MONTH) + 1, c.get(Calendar.YEAR)
    )

    private fun isWeekend(c: Calendar): Boolean {
        val dow = c.get(Calendar.DAY_OF_WEEK)
        return dow == Calendar.SATURDAY || dow == Calendar.SUNDAY
    }

    private fun weekdayNameRu(dow: Int): String = when (dow) {
        Calendar.MONDAY -> "Понедельник"
        Calendar.TUESDAY -> "Вторник"
        Calendar.WEDNESDAY -> "Среда"
        Calendar.THURSDAY -> "Четверг"
        Calendar.FRIDAY -> "Пятница"
        Calendar.SATURDAY -> "Суббота"
        else -> "Воскресенье"
    }

    fun toJson(menu: CanteenMenuData): String {
        val arr = JSONArray()
        for (d in menu.dishes) {
            arr.put(
                JSONObject()
                    .put("meal", d.meal)
                    .put("section", d.section)
                    .put("name", d.name)
                    .put("weight_g", d.weightG ?: JSONObject.NULL)
                    .put("price_rub", d.priceRub ?: JSONObject.NULL)
                    .put("kcal", d.kcal ?: JSONObject.NULL)
            )
        }
        return JSONObject()
            .put("date_iso", menu.dateIso)
            .put("date_formatted", menu.dateFormatted)
            .put("weekday_ru", menu.weekdayRu)
            .put("source_type", menu.sourceType)
            .put("source_badge", menu.sourceBadge)
            .put("source_detail", menu.sourceDetail)
            .put("school_hours", menu.schoolHours)
            .put("total_weight_g", menu.totalWeightG)
            .put("total_kcal", menu.totalKcal)
            .put("total_price_rub", menu.totalPriceRub)
            .put("from_cache", menu.fromCache)
            .put("dishes", arr)
            .toString()
    }

    fun fromJson(raw: String): CanteenMenuData? {
        return try {
            val obj = JSONObject(raw)
            val arr = obj.optJSONArray("dishes") ?: JSONArray()
            val dishes = mutableListOf<CanteenDishItem>()
            for (i in 0 until arr.length()) {
                val d = arr.getJSONObject(i)
                dishes.add(
                    CanteenDishItem(
                        meal = d.optString("meal", "Завтрак"),
                        section = d.optString("section", ""),
                        name = d.optString("name", ""),
                        weightG = if (d.isNull("weight_g")) null else d.optInt("weight_g"),
                        priceRub = if (d.isNull("price_rub")) null else d.optDouble("price_rub").toFloat(),
                        kcal = if (d.isNull("kcal")) null else d.optDouble("kcal").toFloat()
                    )
                )
            }
            CanteenMenuData(
                dateIso = obj.optString("date_iso", ""),
                dateFormatted = obj.optString("date_formatted", ""),
                weekdayRu = obj.optString("weekday_ru", ""),
                sourceType = obj.optString("source_type", "unavailable"),
                sourceBadge = obj.optString("source_badge", ""),
                sourceDetail = obj.optString("source_detail", ""),
                schoolHours = obj.optString("school_hours", CANTEEN_HOURS),
                totalWeightG = obj.optInt("total_weight_g", 0),
                totalKcal = obj.optDouble("total_kcal", 0.0).toFloat(),
                totalPriceRub = obj.optDouble("total_price_rub", 0.0).toFloat(),
                fromCache = obj.optBoolean("from_cache", false),
                dishes = dishes
            )
        } catch (_: Exception) {
            null
        }
    }
}
