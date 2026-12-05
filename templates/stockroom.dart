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
    title: 'Stockroom',
    debugShowCheckedModeBanner: false,
    theme: ThemeData(
      colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xff146558)),
      scaffoldBackgroundColor: const Color(0xfff5f8f6),
    ),
    home: const Stockroom(),
  );
}

class StockItem {
  StockItem(this.name, this.quantity);

  final String name;
  int quantity;
  bool get needsStock => quantity <= 4;
}

class Stockroom extends StatefulWidget {
  const Stockroom({super.key});

  @override
  State<Stockroom> createState() => _StockroomState();
}

class _StockroomState extends State<Stockroom> {
  final _items = [
    StockItem('Canvas totes', 12),
    StockItem('Postcard sets', 3),
    StockItem('Pocket notebooks', 18),
    StockItem('Gift boxes', 0),
  ];
  String _query = '';
  bool _lowOnly = false;

  Future<void> _addItem() async {
    final form = GlobalKey<FormState>();
    var name = '';
    var quantity = 0;
    final item = await showDialog<StockItem>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Add item'),
        content: SingleChildScrollView(
          child: Form(
            key: form,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                TextFormField(
                  autofocus: true,
                  maxLength: 60,
                  decoration: const InputDecoration(labelText: 'Item name'),
                  validator: (value) => (value ?? '').trim().isEmpty
                      ? 'Enter an item name'
                      : null,
                  onSaved: (value) => name = value!.trim(),
                ),
                TextFormField(
                  initialValue: '0',
                  keyboardType: TextInputType.number,
                  decoration: const InputDecoration(labelText: 'Quantity'),
                  validator: (value) {
                    final count = int.tryParse((value ?? '').trim());
                    return count == null || count < 0 || count > 999999
                        ? 'Enter a quantity from 0 to 999999'
                        : null;
                  },
                  onSaved: (value) => quantity = int.parse(value!.trim()),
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
              if (!form.currentState!.validate()) return;
              form.currentState!.save();
              Navigator.pop(context, StockItem(name, quantity));
            },
            child: const Text('Save item'),
          ),
        ],
      ),
    );
    if (item != null && mounted) {
      setState(() => _items.insert(0, item));
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final needsStock = _items.where((item) => item.needsStock).length;
    final total = _items.fold(0, (total, item) => total + item.quantity);
    final visible = _items.where(
      (item) =>
          (!_lowOnly || item.needsStock) &&
          item.name.toLowerCase().contains(_query),
    );
    return Scaffold(
      body: SafeArea(
        child: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 720),
            child: ListView(
              padding: const EdgeInsets.all(20),
              children: [
                Row(
                  children: [
                    Expanded(
                      child: Text(
                        'Stockroom',
                        style: theme.textTheme.headlineSmall,
                      ),
                    ),
                    FilledButton.icon(
                      onPressed: _addItem,
                      icon: const Icon(Icons.add),
                      label: const Text('Add item'),
                    ),
                  ],
                ),
                const SizedBox(height: 18),
                Container(
                  padding: const EdgeInsets.all(20),
                  decoration: BoxDecoration(
                    color: const Color(0xff123e35),
                    borderRadius: BorderRadius.circular(20),
                  ),
                  child: Wrap(
                    spacing: 40,
                    runSpacing: 12,
                    children: [
                      _StockStat(label: 'Units on hand', value: total),
                      _StockStat(label: 'Need restocking', value: needsStock),
                    ],
                  ),
                ),
                const SizedBox(height: 20),
                TextField(
                  decoration: const InputDecoration(
                    labelText: 'Search inventory',
                    prefixIcon: Icon(Icons.search),
                    border: OutlineInputBorder(),
                  ),
                  onChanged: (value) =>
                      setState(() => _query = value.trim().toLowerCase()),
                ),
                Align(
                  alignment: Alignment.centerLeft,
                  child: FilterChip(
                    label: const Text('Low stock'),
                    selected: _lowOnly,
                    onSelected: (value) => setState(() => _lowOnly = value),
                  ),
                ),
                if (visible.isEmpty)
                  const Padding(
                    padding: EdgeInsets.symmetric(vertical: 22),
                    child: Text('No matching items.'),
                  ),
                for (final item in visible)
                  Card(
                    key: ObjectKey(item),
                    child: Padding(
                      padding: const EdgeInsets.fromLTRB(13, 5, 5, 5),
                      child: Row(
                        children: [
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  item.name,
                                  style: theme.textTheme.titleMedium,
                                ),
                                Text(
                                  item.quantity == 0
                                      ? 'Out of stock'
                                      : item.needsStock
                                      ? 'Low stock'
                                      : 'In stock',
                                ),
                              ],
                            ),
                          ),
                          IconButton(
                            onPressed: item.quantity > 0
                                ? () => setState(() => item.quantity--)
                                : null,
                            tooltip: 'Remove one ${item.name}',
                            icon: const Icon(Icons.remove_circle_outline),
                          ),
                          Text('${item.quantity}'),
                          IconButton(
                            onPressed: item.quantity < 999999
                                ? () => setState(() => item.quantity++)
                                : null,
                            tooltip: 'Add one ${item.name}',
                            icon: const Icon(Icons.add_circle_outline),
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

class _StockStat extends StatelessWidget {
  const _StockStat({required this.label, required this.value});

  final String label;
  final int value;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    mainAxisSize: MainAxisSize.min,
    children: [
      Text(label, style: const TextStyle(color: Color(0xffc2e5d8))),
      Text(
        '$value',
        style: const TextStyle(
          color: Colors.white,
          fontSize: 30,
          fontWeight: FontWeight.w700,
        ),
      ),
    ],
  );
}
