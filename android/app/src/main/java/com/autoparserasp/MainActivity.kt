package com.autoparserasp

import android.app.Activity
import android.app.Dialog
import android.appwidget.AppWidgetManager
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Outline
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import android.text.Editable
import android.text.TextWatcher
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewOutlineProvider
import android.view.WindowInsets
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.roundToInt

class MainActivity : Activity() {

    private val executor = Executors.newSingleThreadExecutor()
    private val mainHandler = Handler(Looper.getMainLooper())
    private val canteenReqCounter = AtomicLong(0L)
    private var classDebounceRunnable: Runnable? = null

    private var currentImagePath: String? = null
    private var currentFileTitle: String = "Фото"
    private var currentPage: ParsedSchedulePage? = null
    private var isBusy: Boolean = false
    private var ignoreTextChange: Boolean = false
    private var activeTab: Int = 0 // 0=Schedule, 1=Canteen, 2=Widget

    private var canteenMode: Int = 0 // 0=Today, 1=NextSchoolDay
    private var lastCanteenDayIso: String = ""
    private var currentCanteen: CanteenMenuData? = null
    private var cachedTodayCanteen: CanteenMenuData? = null

    private lateinit var tvTopStatus: TextView
    private lateinit var tabScheduleContainer: LinearLayout
    private lateinit var tabCanteenContainer: LinearLayout
    private lateinit var tabWidgetContainer: LinearLayout
    private lateinit var navSchedule: TextView
    private lateinit var navCanteen: TextView
    private lateinit var navWidget: TextView

    private lateinit var tvDayBanner: TextView
    private lateinit var tvDatePill: TextView
    private lateinit var tvResultTitle: TextView
    private lateinit var progressRow: LinearLayout
    private lateinit var tvStatus: TextView
    private lateinit var chipsScroll: HorizontalScrollView
    private lateinit var chipsContainer: LinearLayout
    private lateinit var lessonsSheet: LinearLayout
    private lateinit var lessonsContainer: LinearLayout
    private lateinit var emptyScheduleCard: LinearLayout
    private lateinit var tvResultEmpty: TextView
    private lateinit var btnPickPhoto: Button
    private lateinit var btnPastePhoto: Button
    private lateinit var photoBarCard: LinearLayout
    private lateinit var ivPreview: ImageView
    private lateinit var tvSelectedFile: TextView
    private lateinit var tvParseMeta: TextView
    private lateinit var btnViewPhoto: Button
    private lateinit var btnNewPhoto: Button
    private lateinit var canteenTeaserCard: LinearLayout
    private lateinit var tvCanteenTeaser: TextView

    private lateinit var tvCanteenWeekday: TextView
    private lateinit var tvCanteenDate: TextView
    private lateinit var tvCanteenBadge: TextView
    private lateinit var btnCanteenRefresh: Button
    private lateinit var chipCanteenToday: TextView
    private lateinit var chipCanteenNext: TextView
    private lateinit var canteenStatsCard: LinearLayout
    private lateinit var tvStatKcal: TextView
    private lateinit var tvStatWeight: TextView
    private lateinit var tvStatPrice: TextView
    private lateinit var tvCanteenEmpty: TextView
    private lateinit var canteenDishesSheet: LinearLayout
    private lateinit var canteenDishesContainer: LinearLayout
    private lateinit var tvCanteenDetail: TextView

    private lateinit var btnPinWidget: Button
    private lateinit var etClass: EditText
    private lateinit var btnParse: Button
    private lateinit var swWeakMobile: Switch

    companion object {
        private const val REQ_PICK_IMAGE = 1001
        private const val KEY_STATE_TAB = "state_tab"
        private const val KEY_STATE_CANTEEN_MODE = "state_canteen_mode"
        private const val KEY_STATE_IMAGE_PATH = "state_image_path"
        private const val KEY_STATE_FILE_TITLE = "state_file_title"
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        // Android 15 edge-to-edge WindowInsets handling
        val rootView = findViewById<View>(android.R.id.content).let { content ->
            (content as? android.view.ViewGroup)?.getChildAt(0) ?: content
        }
        rootView.setOnApplyWindowInsetsListener { v, insets ->
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val sys = insets.getInsets(
                    WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()
                )
                v.setPadding(sys.left, sys.top, sys.right, sys.bottom)
            } else {
                @Suppress("DEPRECATION")
                v.setPadding(
                    insets.systemWindowInsetLeft,
                    insets.systemWindowInsetTop,
                    insets.systemWindowInsetRight,
                    insets.systemWindowInsetBottom
                )
            }
            insets
        }

        tvTopStatus = findViewById(R.id.tv_top_status)
        tabScheduleContainer = findViewById(R.id.tab_schedule_container)
        tabCanteenContainer = findViewById(R.id.tab_canteen_container)
        tabWidgetContainer = findViewById(R.id.tab_widget_container)
        navSchedule = findViewById(R.id.nav_schedule)
        navCanteen = findViewById(R.id.nav_canteen)
        navWidget = findViewById(R.id.nav_widget)

        tvDayBanner = findViewById(R.id.tv_day_banner)
        tvDatePill = findViewById(R.id.tv_date_pill)
        tvResultTitle = findViewById(R.id.tv_result_title)
        progressRow = findViewById(R.id.progress_row)
        tvStatus = findViewById(R.id.tv_status)
        chipsScroll = findViewById(R.id.chips_scroll)
        chipsContainer = findViewById(R.id.classes_chips_container)
        lessonsSheet = findViewById(R.id.lessons_sheet)
        lessonsContainer = findViewById(R.id.lessons_container)
        emptyScheduleCard = findViewById(R.id.empty_schedule_card)
        tvResultEmpty = findViewById(R.id.tv_result_empty)
        btnPickPhoto = findViewById(R.id.btn_pick_photo)
        btnPastePhoto = findViewById(R.id.btn_paste_photo)
        photoBarCard = findViewById(R.id.photo_bar_card)
        ivPreview = findViewById(R.id.iv_preview)
        tvSelectedFile = findViewById(R.id.tv_selected_file)
        tvParseMeta = findViewById(R.id.tv_parse_meta)
        btnViewPhoto = findViewById(R.id.btn_view_photo)
        btnNewPhoto = findViewById(R.id.btn_new_photo)
        canteenTeaserCard = findViewById(R.id.canteen_teaser_card)
        tvCanteenTeaser = findViewById(R.id.tv_canteen_teaser)

        tvCanteenWeekday = findViewById(R.id.tv_canteen_weekday)
        tvCanteenDate = findViewById(R.id.tv_canteen_date)
        tvCanteenBadge = findViewById(R.id.tv_canteen_badge)
        btnCanteenRefresh = findViewById(R.id.btn_canteen_refresh)
        chipCanteenToday = findViewById(R.id.chip_canteen_today)
        chipCanteenNext = findViewById(R.id.chip_canteen_next)
        canteenStatsCard = findViewById(R.id.canteen_stats_card)
        tvStatKcal = findViewById(R.id.tv_stat_kcal)
        tvStatWeight = findViewById(R.id.tv_stat_weight)
        tvStatPrice = findViewById(R.id.tv_stat_price)
        tvCanteenEmpty = findViewById(R.id.tv_canteen_empty)
        canteenDishesSheet = findViewById(R.id.canteen_dishes_sheet)
        canteenDishesContainer = findViewById(R.id.canteen_dishes_container)
        tvCanteenDetail = findViewById(R.id.tv_canteen_detail)

        btnPinWidget = findViewById(R.id.btn_pin_widget)
        etClass = findViewById(R.id.et_class)
        btnParse = findViewById(R.id.btn_parse)
        swWeakMobile = findViewById(R.id.sw_weak_mobile)

        swWeakMobile.isChecked = ScheduleStorage.getWeakMobile(this)
        swWeakMobile.setOnCheckedChangeListener { _, isChecked ->
            ScheduleStorage.saveWeakMobile(applicationContext, isChecked)
        }

        if (savedInstanceState != null) {
            activeTab = savedInstanceState.getInt(KEY_STATE_TAB, 0)
            canteenMode = savedInstanceState.getInt(KEY_STATE_CANTEEN_MODE, 0)
            currentImagePath = savedInstanceState.getString(KEY_STATE_IMAGE_PATH)
            currentFileTitle = savedInstanceState.getString(KEY_STATE_FILE_TITLE) ?: "Фото"
            currentImagePath?.let { p ->
                if (File(p).exists()) {
                    tvSelectedFile.text = currentFileTitle
                    loadThumbAsync(p)
                } else {
                    currentImagePath = null
                }
            }
        }

        val previewRadiusPx = dp(8).toFloat()
        ivPreview.clipToOutline = true
        ivPreview.outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) {
                outline.setRoundRect(0, 0, view.width, view.height, previewRadiusPx)
            }
        }

        navSchedule.setOnClickListener { switchTab(0) }
        navCanteen.setOnClickListener { switchTab(1) }
        navWidget.setOnClickListener { switchTab(2) }
        canteenTeaserCard.setOnClickListener { switchTab(1) }

        val openViewerClick = View.OnClickListener { openImageViewer() }
        ivPreview.setOnClickListener(openViewerClick)
        btnViewPhoto.setOnClickListener(openViewerClick)

        val pickClick = View.OnClickListener {
            if (isBusy) {
                Toast.makeText(this, "Дождитесь завершения распознавания", Toast.LENGTH_SHORT).show()
                return@OnClickListener
            }
            val intent = Intent(Intent.ACTION_GET_CONTENT).apply {
                type = "image/*"
                addCategory(Intent.CATEGORY_OPENABLE)
            }
            startActivityForResult(Intent.createChooser(intent, "Выберите фото расписания"), REQ_PICK_IMAGE)
        }
        btnPickPhoto.setOnClickListener(pickClick)
        btnNewPhoto.setOnClickListener(pickClick)
        btnPastePhoto.setOnClickListener {
            if (isBusy) {
                Toast.makeText(this, "Дождитесь завершения распознавания", Toast.LENGTH_SHORT).show()
                return@setOnClickListener
            }
            pasteImageFromClipboard()
        }
        btnParse.setOnClickListener {
            if (isBusy) return@setOnClickListener
            startParse()
        }
        btnPinWidget.setOnClickListener { pinWidgetToHomeScreen() }

        btnCanteenRefresh.setOnClickListener { fetchCanteen(forceRefresh = true) }
        chipCanteenToday.setOnClickListener {
            canteenMode = 0
            updateCanteenChips()
            fetchCanteen(forceRefresh = false)
        }
        chipCanteenNext.setOnClickListener {
            canteenMode = 1
            updateCanteenChips()
            fetchCanteen(forceRefresh = false)
        }

        ignoreTextChange = true
        etClass.setText(ScheduleStorage.getSelectedClass(this))
        ignoreTextChange = false

        // Pure Kotlin fast normalizer + 250ms debounce (no JNI loadLibrary on UI thread keystrokes)
        etClass.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
            override fun afterTextChanged(s: Editable?) {
                if (ignoreTextChange) return
                classDebounceRunnable?.let { mainHandler.removeCallbacks(it) }
                val rawText = s?.toString().orEmpty()
                val task = Runnable {
                    if (isDestroyed || isFinishing) return@Runnable
                    val normalized = normalizeClassFast(rawText)
                    if (normalized.isNotBlank()) {
                        ScheduleStorage.saveSelectedClass(applicationContext, normalized)
                        currentPage?.let { page ->
                            renderClassChips(page, normalized)
                            renderClassLessons(page, normalized)
                            ScheduleWidgetProvider.updateAllWidgets(applicationContext)
                        }
                    }
                }
                classDebounceRunnable = task
                mainHandler.postDelayed(task, 250L)
            }
        })

        etClass.setOnEditorActionListener { v, actionId, _ ->
            if (actionId == EditorInfo.IME_ACTION_DONE) {
                classDebounceRunnable?.let { mainHandler.removeCallbacks(it) }
                val normalized = normalizeClassFast(etClass.text.toString()).ifBlank { "7А" }
                setClassInputProgrammatic(normalized)
                ScheduleStorage.saveSelectedClass(applicationContext, normalized)
                currentPage?.let { page ->
                    renderClassChips(page, normalized)
                    renderClassLessons(page, normalized)
                    ScheduleWidgetProvider.updateAllWidgets(applicationContext)
                }
                val imm = getSystemService(INPUT_METHOD_SERVICE) as? InputMethodManager
                imm?.hideSoftInputFromWindow(v.windowToken, 0)
                v.clearFocus()
                true
            } else {
                false
            }
        }

        ScheduleStorage.loadParsedPage(this)?.let { saved ->
            currentPage = saved
            renderPage(saved, null)
        }
        ScheduleStorage.loadCanteenMenu(this)?.let { savedMenu ->
            if (savedMenu.dateIso == CanteenFetcher.todayIso()) {
                cachedTodayCanteen = savedMenu
                currentCanteen = savedMenu
                renderCanteenMenu(savedMenu)
            }
        }
        updateCanteenChips()
        switchTab(activeTab)
        fetchCanteen(forceRefresh = false)

        handleShareIntent(intent)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putInt(KEY_STATE_TAB, activeTab)
        outState.putInt(KEY_STATE_CANTEEN_MODE, canteenMode)
        outState.putString(KEY_STATE_IMAGE_PATH, currentImagePath)
        outState.putString(KEY_STATE_FILE_TITLE, currentFileTitle)
    }

    override fun onDestroy() {
        classDebounceRunnable?.let { mainHandler.removeCallbacks(it) }
        executor.shutdownNow()
        super.onDestroy()
    }

    private fun switchTab(idx: Int) {
        activeTab = idx
        tabScheduleContainer.visibility = if (idx == 0) View.VISIBLE else View.GONE
        tabCanteenContainer.visibility = if (idx == 1) View.VISIBLE else View.GONE
        tabWidgetContainer.visibility = if (idx == 2) View.VISIBLE else View.GONE

        navSchedule.setBackgroundResource(if (idx == 0) R.drawable.badge_amber_bg else 0)
        navSchedule.setTextColor(Color.parseColor(if (idx == 0) "#4A8FE7" else "#8697B0"))

        navCanteen.setBackgroundResource(if (idx == 1) R.drawable.badge_amber_bg else 0)
        navCanteen.setTextColor(Color.parseColor(if (idx == 1) "#4A8FE7" else "#8697B0"))

        navWidget.setBackgroundResource(if (idx == 2) R.drawable.badge_amber_bg else 0)
        navWidget.setTextColor(Color.parseColor(if (idx == 2) "#4A8FE7" else "#8697B0"))
    }

    override fun onResume() {
        super.onResume()
        val today = CanteenFetcher.todayIso()
        if (lastCanteenDayIso.isNotEmpty() && lastCanteenDayIso != today) {
            cachedTodayCanteen = null
            canteenMode = 0
            updateCanteenChips()
            fetchCanteen(forceRefresh = false)
        }
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        if (intent != null) handleShareIntent(intent)
    }

    private fun handleShareIntent(intent: Intent) {
        if (intent.action == Intent.ACTION_SEND && intent.type?.startsWith("image/") == true) {
            if (isBusy) {
                Toast.makeText(this, "Дождитесь завершения распознавания", Toast.LENGTH_SHORT).show()
                return
            }
            @Suppress("DEPRECATION")
            val uri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                intent.getParcelableExtra(Intent.EXTRA_STREAM)
            }
            if (uri != null) {
                loadImageFromUriAsync(uri, resolveDisplayName(uri) ?: "Фото из Поделиться")
            }
        }
    }

    private fun pasteImageFromClipboard() {
        val clipboard = getSystemService(CLIPBOARD_SERVICE) as? ClipboardManager
        val clip = clipboard?.primaryClip
        if (clip == null || clip.itemCount == 0) {
            Toast.makeText(this, "Буфер обмена пуст", Toast.LENGTH_SHORT).show()
            return
        }
        for (i in 0 until clip.itemCount) {
            val uri = clip.getItemAt(i).uri
            if (uri != null) {
                loadImageFromUriAsync(uri, "Вставлено из буфера")
                return
            }
        }
        Toast.makeText(this, "В буфере нет картинки", Toast.LENGTH_SHORT).show()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_PICK_IMAGE && resultCode == RESULT_OK) {
            if (isBusy) {
                Toast.makeText(this, "Дождитесь завершения распознавания", Toast.LENGTH_SHORT).show()
                return
            }
            val uri: Uri = data?.data ?: return
            loadImageFromUriAsync(uri, resolveDisplayName(uri) ?: "Фото из галереи")
        }
    }

    private fun loadImageFromUriAsync(uri: Uri, title: String) {
        if (isBusy) return
        setUiBusy(true)
        tvStatus.text = "Загружаем фото…"
        val appCtx = applicationContext
        val oldPath = currentImagePath

        executor.execute {
            val copied = try {
                val outFile = File(appCtx.cacheDir, "input_schedule_${System.nanoTime()}.jpg")
                appCtx.contentResolver.openInputStream(uri)?.use { input ->
                    FileOutputStream(outFile).use { output -> input.copyTo(output) }
                } ?: throw IllegalStateException("Не удалось открыть поток изображения")
                if (!outFile.exists() || outFile.length() == 0L) {
                    outFile.delete()
                    throw IllegalStateException("Пустой файл изображения")
                }
                val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeFile(outFile.absolutePath, bounds)
                if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
                    outFile.delete()
                    throw IllegalStateException("Файл не является изображением")
                }
                val thumb = decodeSampledBitmap(outFile.absolutePath, 160, 160)
                Triple(outFile.absolutePath, thumb, null as String?)
            } catch (t: Throwable) {
                Triple(null, null, t.message ?: t.toString())
            }

            runOnUiThread {
                if (isDestroyed || isFinishing) return@runOnUiThread
                val (newPath, thumb, err) = copied
                if (newPath == null) {
                    setUiBusy(false)
                    Toast.makeText(this, "Ошибка чтения фото: $err", Toast.LENGTH_LONG).show()
                    return@runOnUiThread
                }
                if (oldPath != null && oldPath != newPath) {
                    runCatching { File(oldPath).delete() }
                }
                currentImagePath = newPath
                currentFileTitle = title
                tvSelectedFile.text = title
                thumb?.let { ivPreview.setImageBitmap(it) }
                switchTab(0)
                startParseInternal()
            }
        }
    }

    private fun loadThumbAsync(path: String) {
        executor.execute {
            val bmp = try {
                decodeSampledBitmap(path, 160, 160)
            } catch (_: Throwable) {
                null
            }
            if (bmp != null) {
                runOnUiThread {
                    if (!isDestroyed && !isFinishing && currentImagePath == path) {
                        ivPreview.setImageBitmap(bmp)
                    }
                }
            }
        }
    }

    private fun resolveDisplayName(uri: Uri): String? {
        return try {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun openImageViewer() {
        val path = currentImagePath ?: return
        if (!File(path).exists()) return
        val title = currentFileTitle
        executor.execute {
            val bmp = try {
                decodeSampledBitmap(path, 1400, 1400)
            } catch (_: OutOfMemoryError) {
                null
            } catch (_: Throwable) {
                null
            }
            runOnUiThread {
                if (isDestroyed || isFinishing) return@runOnUiThread
                if (bmp == null) {
                    Toast.makeText(this, "Не удалось открыть фото", Toast.LENGTH_SHORT).show()
                    return@runOnUiThread
                }
                val dialog = Dialog(this, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
                dialog.setContentView(R.layout.image_viewer_dialog)
                dialog.findViewById<TextView>(R.id.tv_viewer_title).text = title
                dialog.findViewById<ImageView>(R.id.iv_viewer_full).setImageBitmap(bmp)
                dialog.findViewById<Button>(R.id.btn_close_viewer).setOnClickListener { dialog.dismiss() }
                dialog.findViewById<ImageView>(R.id.iv_viewer_full).setOnClickListener { dialog.dismiss() }
                dialog.show()
            }
        }
    }

    private fun decodeSampledBitmap(path: String, reqW: Int, reqH: Int): Bitmap? {
        val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, opts)
        if (opts.outWidth <= 0 || opts.outHeight <= 0) return null
        var sample = 1
        while (opts.outWidth / sample > reqW * 2 || opts.outHeight / sample > reqH * 2) sample *= 2
        return BitmapFactory.decodeFile(path, BitmapFactory.Options().apply { inSampleSize = sample })
    }

    private fun setUiBusy(busy: Boolean) {
        isBusy = busy
        val alpha = if (busy) 0.5f else 1.0f
        for (v in listOf(btnPickPhoto, btnPastePhoto, btnNewPhoto, btnParse, swWeakMobile, etClass)) {
            v.isEnabled = !busy
            v.alpha = alpha
        }
        progressRow.visibility = if (busy) View.VISIBLE else View.GONE
        tvTopStatus.text = if (busy) "OCR…" else "Готов"
    }

    private fun setClassInputProgrammatic(value: String) {
        ignoreTextChange = true
        etClass.setText(value)
        etClass.setSelection(value.length)
        ignoreTextChange = false
    }

    private fun normalizeClassFast(raw: String): String {
        val cleaned = raw.trim().lowercase(Locale.ROOT)
            .replace("класс", "")
            .replace("кл.", "")
            .replace("кл", "")
            .filter { it.isLetterOrDigit() }
            .uppercase(Locale.ROOT)
        val mapped = buildString(cleaned.length) {
            for (c in cleaned) {
                append(
                    when (c) {
                        'A' -> 'А'
                        'B' -> 'Б' // Matches Rust normalize_class_query (OCR maps Cyrillic 'Б' -> Latin 'B')
                        'C' -> 'С'
                        'E' -> 'Е'
                        'K' -> 'К'
                        'M' -> 'М'
                        'H' -> 'Н'
                        'O' -> 'О'
                        'P' -> 'Р'
                        'T' -> 'Т'
                        'X' -> 'Х'
                        'V' -> 'В'
                        else -> c
                    }
                )
            }
        }
        return mapped
    }

    private fun ensureModelsExtracted(appCtx: android.content.Context): File {
        val modelsRoot = File(appCtx.filesDir, "models")
        val filesToCopy = listOf(
            "models/det/inference.onnx",
            "models/det/inference.yml",
            "models/rec/inference.onnx",
            "models/rec/inference.yml"
        )
        for (rel in filesToCopy) {
            val target = File(appCtx.filesDir, rel)
            val expectedLen = try {
                appCtx.assets.openFd(rel).use { it.length }
            } catch (_: Exception) {
                -1L
            }
            val alreadyValid = target.exists() && target.length() > 0L &&
                (expectedLen <= 0L || target.length() == expectedLen)
            if (!alreadyValid) {
                target.parentFile?.mkdirs()
                val tmp = File(target.parentFile, "${target.name}.tmp")
                appCtx.assets.open(rel).use { input ->
                    FileOutputStream(tmp).use { output -> input.copyTo(output) }
                }
                if (!tmp.renameTo(target)) {
                    target.delete()
                    if (!tmp.renameTo(target)) {
                        tmp.delete()
                        throw IllegalStateException("Не удалось распаковать модель $rel")
                    }
                }
            }
        }
        return modelsRoot
    }

    private fun startParse() {
        if (currentImagePath == null) {
            Toast.makeText(this, "Сначала выберите или вставьте фото", Toast.LENGTH_SHORT).show()
            return
        }
        setUiBusy(true)
        startParseInternal()
    }

    private fun startParseInternal() {
        val imgPath = currentImagePath ?: run {
            setUiBusy(false)
            return
        }
        val normalizedClass = normalizeClassFast(etClass.text.toString()).ifBlank { "7А" }
        setClassInputProgrammatic(normalizedClass)
        ScheduleStorage.saveSelectedClass(applicationContext, normalizedClass)
        val weakMode = swWeakMobile.isChecked
        val appCtx = applicationContext
        tvStatus.text = "Разбираем таблицу…"

        val startNs = System.nanoTime()
        executor.execute {
            val resultStr = try {
                val modelsDir = ensureModelsExtracted(appCtx)
                NativeParser.parseScheduleJson(modelsDir.absolutePath, imgPath, weakMode)
            } catch (t: Throwable) {
                JSONObject().put("ok", false).put("error", t.message ?: t.toString()).toString()
            }
            val elapsedSec = (System.nanoTime() - startNs) / 1_000_000_000.0
            runOnUiThread {
                if (isDestroyed || isFinishing) return@runOnUiThread
                setUiBusy(false)
                handleParseResponse(resultStr, normalizedClass, elapsedSec)
            }
        }
    }

    private fun handleParseResponse(jsonStr: String, selectedClass: String, elapsedSec: Double) {
        try {
            val root = JSONObject(jsonStr)
            if (!root.optBoolean("ok", false)) {
                val err = root.optString("error", "Неизвестная ошибка OCR")
                tvParseMeta.text = "Ошибка распознавания"
                tvTopStatus.text = "Ошибка"
                Toast.makeText(this, "Ошибка OCR: $err", Toast.LENGTH_LONG).show()
                return
            }
            val pageJson = root.getJSONObject("page").toString()
            val parsed = ScheduleStorage.parsePageFromJson(pageJson)
            if (parsed == null) {
                tvParseMeta.text = "Ошибка разбора ответа"
                Toast.makeText(this, "Не удалось разобрать данные расписания", Toast.LENGTH_LONG).show()
                return
            }
            ScheduleStorage.saveParsedPage(applicationContext, pageJson, selectedClass)
            ScheduleWidgetProvider.updateAllWidgets(applicationContext)
            currentPage = parsed
            renderPage(parsed, elapsedSec)
        } catch (e: Exception) {
            tvParseMeta.text = "Ошибка ответа"
            Toast.makeText(this, "Ошибка: ${e.message}", Toast.LENGTH_LONG).show()
        }
    }

    private fun renderPage(page: ParsedSchedulePage, elapsedSec: Double?) {
        tvDayBanner.text = (page.weekday ?: "РАСПИСАНИЕ").uppercase(Locale.ROOT)
        tvDatePill.text = page.date ?: "Сегодня"
        emptyScheduleCard.visibility = View.GONE
        photoBarCard.visibility = View.VISIBLE

        if (elapsedSec != null) {
            tvParseMeta.text = String.format(Locale.US, "%.2f с • классов: %d", elapsedSec, page.classes.size)
            tvTopStatus.text = String.format(Locale.US, "%.1f с", elapsedSec)
        }

        val selected = normalizeClassFast(etClass.text.toString()).ifBlank { "7А" }
        renderClassChips(page, selected)
        renderClassLessons(page, selected)
    }

    private fun renderClassChips(page: ParsedSchedulePage, selected: String) {
        chipsContainer.removeAllViews()
        if (page.classes.isEmpty()) {
            chipsScroll.visibility = View.GONE
            return
        }
        chipsScroll.visibility = View.VISIBLE

        for ((idx, cls) in page.classes.withIndex()) {
            val active = cls.className == selected
            val chip = TextView(this).apply {
                text = cls.className
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f)
                setTypeface(null, Typeface.BOLD)
                gravity = Gravity.CENTER
                setBackgroundResource(if (active) R.drawable.chip_active_bg else R.drawable.chip_inactive_bg)
                setTextColor(Color.parseColor(if (active) "#FFFFFF" else "#526682"))
                setPadding(dp(15), dp(7), dp(15), dp(7))
                val lp = LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, dp(34))
                if (idx > 0) lp.marginStart = dp(6)
                layoutParams = lp
                setOnClickListener {
                    if (isBusy) return@setOnClickListener
                    setClassInputProgrammatic(cls.className)
                    ScheduleStorage.saveSelectedClass(applicationContext, cls.className)
                    ScheduleWidgetProvider.updateAllWidgets(applicationContext)
                    renderClassChips(page, cls.className)
                    renderClassLessons(page, cls.className)
                }
            }
            chipsContainer.addView(chip)
        }
    }

    private fun renderClassLessons(page: ParsedSchedulePage, selectedClass: String) {
        lessonsContainer.removeAllViews()
        val cls = page.classes.firstOrNull { it.className == selectedClass }
        if (cls == null || cls.lessons.isEmpty()) {
            tvResultTitle.text = selectedClass
            lessonsSheet.visibility = View.GONE
            emptyScheduleCard.visibility = View.VISIBLE
            tvResultEmpty.text = "Класс «$selectedClass» не найден"
            return
        }
        emptyScheduleCard.visibility = View.GONE
        lessonsSheet.visibility = View.VISIBLE
        tvResultTitle.text = "${cls.className} • ${cls.lessons.size} ур."

        for ((idx, l) in cls.lessons.withIndex()) {
            if (idx > 0) {
                val divider = View(this).apply {
                    setBackgroundColor(Color.parseColor("#E6EDF7"))
                    layoutParams = LinearLayout.LayoutParams(
                        LinearLayout.LayoutParams.MATCH_PARENT,
                        dp(1)
                    ).apply { marginStart = dp(30) }
                }
                lessonsContainer.addView(divider)
            }
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(0, dp(11), 0, dp(11))
            }
            val numView = TextView(this).apply {
                text = String.format(Locale.US, "%02d", l.number)
                setTextColor(Color.parseColor("#8697B0"))
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
                typeface = Typeface.MONOSPACE
                layoutParams = LinearLayout.LayoutParams(dp(26), LinearLayout.LayoutParams.WRAP_CONTENT)
            }
            val subjView = TextView(this).apply {
                text = l.subject.ifBlank { "—" }
                setTextColor(Color.parseColor("#0F1E36"))
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 14.5f)
                setTypeface(null, Typeface.BOLD)
                maxLines = 2
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                    marginStart = dp(6)
                    marginEnd = dp(8)
                }
            }
            row.addView(numView)
            row.addView(subjView)

            if (l.room.isNotBlank()) {
                val roomView = TextView(this).apply {
                    text = l.room
                    setBackgroundResource(R.drawable.badge_room_bg)
                    setTextColor(Color.parseColor("#1D7A72"))
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
                    setTypeface(null, Typeface.BOLD)
                    setPadding(dp(8), dp(3), dp(8), dp(3))
                }
                row.addView(roomView)
            }
            lessonsContainer.addView(row)
        }
    }

    private fun updateCanteenChips() {
        chipCanteenToday.setBackgroundResource(if (canteenMode == 0) R.drawable.seg_active_bg else 0)
        chipCanteenToday.setTextColor(Color.parseColor(if (canteenMode == 0) "#FFFFFF" else "#526682"))

        chipCanteenNext.setBackgroundResource(if (canteenMode == 1) R.drawable.seg_active_bg else 0)
        chipCanteenNext.setTextColor(Color.parseColor(if (canteenMode == 1) "#FFFFFF" else "#526682"))
    }

    private fun fetchCanteen(forceRefresh: Boolean) {
        val reqId = canteenReqCounter.incrementAndGet()
        val reqTodayIso = CanteenFetcher.todayIso()
        lastCanteenDayIso = reqTodayIso
        val targetIso = if (canteenMode == 1) CanteenFetcher.nextSchoolDayIso() else reqTodayIso
        val appCtx = applicationContext

        tvCanteenBadge.text = "Загрузка…"
        btnCanteenRefresh.isEnabled = false
        btnCanteenRefresh.alpha = 0.5f

        executor.execute {
            val menu = CanteenFetcher.fetchForDate(appCtx, targetIso, forceRefresh)
            if (targetIso == reqTodayIso) {
                ScheduleStorage.saveCanteenMenu(appCtx, menu)
            }
            runOnUiThread {
                if (isDestroyed || isFinishing) return@runOnUiThread
                if (reqId != canteenReqCounter.get()) return@runOnUiThread
                btnCanteenRefresh.isEnabled = true
                btnCanteenRefresh.alpha = 1.0f
                if (menu.dateIso == CanteenFetcher.todayIso()) {
                    cachedTodayCanteen = menu
                }
                currentCanteen = menu
                renderCanteenMenu(menu)
                ScheduleWidgetProvider.updateAllWidgets(appCtx)
            }
        }
    }

    private fun renderCanteenMenu(menu: CanteenMenuData) {
        tvCanteenWeekday.text = menu.weekdayRu.uppercase(Locale.ROOT)
        tvCanteenDate.text = menu.dateFormatted
        tvCanteenBadge.text = menu.sourceBadge

        when (menu.sourceType) {
            "exact" -> {
                tvCanteenBadge.setBackgroundResource(R.drawable.badge_amber_bg)
                tvCanteenBadge.setTextColor(Color.parseColor("#2E6EC4"))
            }
            "predicted" -> {
                tvCanteenBadge.setBackgroundResource(R.drawable.badge_num_bg)
                tvCanteenBadge.setTextColor(Color.parseColor("#5A60C2"))
            }
            else -> {
                tvCanteenBadge.setBackgroundResource(R.drawable.chip_inactive_bg)
                tvCanteenBadge.setTextColor(Color.parseColor("#526682"))
            }
        }

        val todayIso = CanteenFetcher.todayIso()
        val teaserData = cachedTodayCanteen?.takeIf { it.dateIso == todayIso }
        tvCanteenTeaser.text = when {
            teaserData == null -> "Загружаем меню дня…"
            teaserData.dishes.isEmpty() -> teaserData.sourceBadge
            else -> "${teaserData.dishes[0].name} • ${teaserData.totalKcal.roundToInt()} ккал • ${teaserData.totalPriceRub.roundToInt()} ₽"
        }

        canteenDishesContainer.removeAllViews()
        if (menu.dishes.isEmpty()) {
            canteenStatsCard.visibility = View.GONE
            canteenDishesSheet.visibility = View.GONE
            tvCanteenEmpty.visibility = View.VISIBLE
            tvCanteenEmpty.text = menu.sourceDetail
            tvCanteenDetail.text = menu.schoolHours
            return
        }

        tvCanteenEmpty.visibility = View.GONE
        canteenStatsCard.visibility = View.VISIBLE
        canteenDishesSheet.visibility = View.VISIBLE
        tvStatKcal.text = "${menu.totalKcal.roundToInt()}"
        tvStatWeight.text = "${menu.totalWeightG} г"
        tvStatPrice.text = "${menu.totalPriceRub.roundToInt()} ₽"

        for ((idx, d) in menu.dishes.withIndex()) {
            if (idx > 0) {
                val divider = View(this).apply {
                    setBackgroundColor(Color.parseColor("#E6EDF7"))
                    layoutParams = LinearLayout.LayoutParams(
                        LinearLayout.LayoutParams.MATCH_PARENT,
                        dp(1)
                    )
                }
                canteenDishesContainer.addView(divider)
            }
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(0, dp(11), 0, dp(11))
            }
            val left = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                    marginEnd = dp(10)
                }
            }
            left.addView(TextView(this).apply {
                text = d.name
                setTextColor(Color.parseColor("#0F1E36"))
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
                setTypeface(null, Typeface.BOLD)
            })
            val subParts = mutableListOf<String>()
            if (d.section.isNotBlank()) subParts.add(d.section)
            d.weightG?.let { subParts.add("$it г") }
            if (subParts.isNotEmpty()) {
                left.addView(TextView(this).apply {
                    text = subParts.joinToString(" • ")
                    setTextColor(Color.parseColor("#8697B0"))
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
                })
            }
            row.addView(left)

            val right = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.END
            }
            d.priceRub?.let {
                right.addView(TextView(this).apply {
                    text = "${it.roundToInt()} ₽"
                    setTextColor(Color.parseColor("#0F1E36"))
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
                    setTypeface(null, Typeface.BOLD)
                })
            }
            d.kcal?.let {
                right.addView(TextView(this).apply {
                    text = "${it.roundToInt()} ккал"
                    setTextColor(Color.parseColor("#2E6EC4"))
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f)
                })
            }
            row.addView(right)
            canteenDishesContainer.addView(row)
        }

        tvCanteenDetail.text = "${menu.sourceDetail} • ${menu.schoolHours}"
    }

    private fun pinWidgetToHomeScreen() {
        val manager = getSystemService(AppWidgetManager::class.java)
        val provider = ComponentName(this, ScheduleWidgetProvider::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && manager.isRequestPinAppWidgetSupported) {
            if (!manager.requestPinAppWidget(provider, null, null)) {
                Toast.makeText(this, "Зажмите рабочий стол → Виджеты → «АнтиМыло»", Toast.LENGTH_LONG).show()
            }
        } else {
            Toast.makeText(this, "Откройте рабочий стол → Виджеты → «АнтиМыло»", Toast.LENGTH_LONG).show()
        }
    }

    private fun dp(v: Int): Int {
        return TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            v.toFloat(),
            resources.displayMetrics
        ).toInt()
    }
}
