import 'package:flutter/material.dart';

import 'freeflow_backends.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await FreeflowBackends.initialize();
  runApp(const FreeflowApp());
}

class FreeflowApp extends StatelessWidget {
  const FreeflowApp({super.key});

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Pocket ledger',
    debugShowCheckedModeBanner: false,
    theme: ThemeData(
      colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xffa8442b)),
      scaffoldBackgroundColor: const Color(0xfffff8f4),
    ),
    home: const PocketLedger(),
  );
}

enum Category {
  food('Food', Icons.restaurant_outlined),
  travel('Travel', Icons.train_outlined),
  home('Home', Icons.home_outlined),
  other('Other', Icons.category_outlined);

  const Category(this.label, this.icon);

  final String label;
  final IconData icon;
}

class Expense {
  const Expense(this.name, this.cents, this.category);

  final String name;
  final int cents;
  final Category category;
}

String money(int cents) =>
    '€${cents ~/ 100}.${(cents % 100).toString().padLeft(2, '0')}';

int? readCents(String input) {
  final value = RegExp(
    r'^([0-9]{1,6})(?:[.,]([0-9]{1,2}))?$',
  ).firstMatch(input.trim());
  if (value == null) return null;
  final cents =
      int.parse(value[1]!) * 100 + int.parse((value[2] ?? '').padRight(2, '0'));
  return cents > 0 ? cents : null;
}

class PocketLedger extends StatefulWidget {
  const PocketLedger({super.key});

  @override
  State<PocketLedger> createState() => _PocketLedgerState();
}

class _PocketLedgerState extends State<PocketLedger> {
  final _entries = [
    const Expense('Weekend groceries', 3850, Category.food),
    const Expense('Day ticket', 960, Category.travel),
    const Expense('Desk lamp', 2490, Category.home),
  ];
  Category? _filter;

  Future<void> _newExpense() async {
    final key = GlobalKey<FormState>();
    var title = '';
    var cents = 0;
    var category = Category.food;
    final entry = await showDialog<Expense>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Add expense'),
        content: SingleChildScrollView(
          child: Form(
            key: key,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                TextFormField(
                  autofocus: true,
                  maxLength: 70,
                  decoration: const InputDecoration(labelText: 'Description'),
                  validator: (value) => (value ?? '').trim().isEmpty
                      ? 'Describe this expense'
                      : null,
                  onSaved: (value) => title = value!.trim(),
                ),
                TextFormField(
                  keyboardType: const TextInputType.numberWithOptions(
                    decimal: true,
                  ),
                  decoration: const InputDecoration(
                    labelText: 'Amount in euros',
                  ),
                  validator: (value) => readCents(value ?? '') == null
                      ? 'Enter a positive amount'
                      : null,
                  onSaved: (value) => cents = readCents(value!)!,
                ),
                DropdownMenu<Category>(
                  initialSelection: Category.food,
                  label: const Text('Category'),
                  expandedInsets: EdgeInsets.zero,
                  dropdownMenuEntries: Category.values
                      .map(
                        (category) => DropdownMenuEntry(
                          value: category,
                          label: category.label,
                        ),
                      )
                      .toList(),
                  onSelected: (value) => category = value ?? Category.food,
                ),
              ],
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () {
              if (!key.currentState!.validate()) return;
              key.currentState!.save();
              Navigator.pop(context, Expense(title, cents, category));
            },
            child: const Text('Save expense'),
          ),
        ],
      ),
    );
    if (entry != null && mounted) {
      setState(() {
        _entries.insert(0, entry);
        _filter = null;
      });
    }
  }

  void _remove(Expense entry) {
    final index = _entries.indexOf(entry);
    setState(() => _entries.removeAt(index));
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text('Removed ${entry.name}'),
        action: SnackBarAction(
          label: 'Undo',
          onPressed: () => setState(
            () =>
                _entries.insert(index.clamp(0, _entries.length).toInt(), entry),
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final visible = _entries
        .where((entry) => _filter == null || _filter == entry.category)
        .toList();
    final total = visible.fold(0, (sum, entry) => sum + entry.cents);
    return Scaffold(
      body: SafeArea(
        child: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 680),
            child: ListView(
              padding: const EdgeInsets.all(20),
              children: [
                Text('Pocket ledger', style: theme.textTheme.headlineMedium),
                const SizedBox(height: 16),
                Container(
                  padding: const EdgeInsets.all(20),
                  decoration: BoxDecoration(
                    color: const Color(0xff602c27),
                    borderRadius: BorderRadius.circular(24),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        _filter?.label ?? 'Total spending',
                        style: const TextStyle(color: Color(0xffffd6c7)),
                      ),
                      Text(
                        money(total),
                        style: const TextStyle(
                          color: Colors.white,
                          fontSize: 42,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                      const SizedBox(height: 10),
                      FilledButton.tonalIcon(
                        onPressed: _newExpense,
                        icon: const Icon(Icons.add),
                        label: const Text('Add expense'),
                      ),
                    ],
                  ),
                ),
                const SizedBox(height: 14),
                Wrap(
                  spacing: 6,
                  children: [
                    ChoiceChip(
                      label: const Text('All'),
                      selected: _filter == null,
                      onSelected: (_) => setState(() => _filter = null),
                    ),
                    for (final category in Category.values)
                      ChoiceChip(
                        label: Text(category.label),
                        selected: _filter == category,
                        onSelected: (_) => setState(() => _filter = category),
                      ),
                  ],
                ),
                const SizedBox(height: 8),
                if (visible.isEmpty) const Text('No expenses here yet.'),
                for (final entry in visible)
                  Card(
                    key: ObjectKey(entry),
                    child: ListTile(
                      leading: CircleAvatar(
                        child: Icon(entry.category.icon, size: 19),
                      ),
                      title: Text(entry.name),
                      subtitle: Text(entry.category.label),
                      trailing: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(
                            money(entry.cents),
                            style: theme.textTheme.titleSmall,
                          ),
                          IconButton(
                            onPressed: () => _remove(entry),
                            tooltip: 'Remove ${entry.name}',
                            icon: const Icon(Icons.close, size: 18),
                          ),
                        ],
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
